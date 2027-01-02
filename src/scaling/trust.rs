//! The UAC prompt names an unsigned file at a path, so it can't reveal that the
//! file was replaced. Refuse to elevate the app when another ordinary account
//! could have done that. The user's own access to the folder is expected.
use super::access::wide;
use anyhow::{Context, Result, ensure};
use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows_registry::LOCAL_MACHINE;
use windows_sys::Win32::{
    Foundation::{ERROR_NONE_MAPPED, GENERIC_ALL, GENERIC_WRITE, GetLastError, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACL,
        Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSidIdentifierAuthority, GetSidSubAuthority,
        GetSidSubAuthorityCount, GetTokenInformation, INHERIT_ONLY_ACE, IsWellKnownSid,
        LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
        WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid, WinCreatorOwnerSid,
        WinLocalSystemSid,
    },
    Storage::FileSystem::{
        DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_WRITE_DATA, WRITE_DAC, WRITE_OWNER,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

const CONTROL: u32 = WRITE_DAC | WRITE_OWNER | GENERIC_ALL;
// On a folder the two data rights mean adding files and subfolders.
const FILE: u32 = CONTROL | DELETE | GENERIC_WRITE | FILE_WRITE_DATA | FILE_APPEND_DATA;
const FOLDER: u32 = FILE | FILE_DELETE_CHILD;
// Further up only renaming or deleting the path matters, not new siblings.
const ROOT: u32 = CONTROL | FILE_DELETE_CHILD;
const PARENT: u32 = ROOT | DELETE;

#[repr(C)]
struct UserInfo20 {
    name: *mut u16,
    full_name: *mut u16,
    comment: *mut u16,
    flags: u32,
    id: u32,
}

#[link(name = "netapi32")]
unsafe extern "system" {
    fn NetUserEnum(
        server: *const u16,
        level: u32,
        filter: u32,
        buffer: *mut *mut u8,
        preferred: u32,
        read: *mut u32,
        total: *mut u32,
        resume: *mut u32,
    ) -> u32;
    fn NetGetJoinInformation(server: *const u16, name: *mut *mut u16, status: *mut i32) -> u32;
    fn NetApiBufferFree(buffer: *const core::ffi::c_void) -> u32;
}

/// The account of this process. An approved prompt may use another one.
/// Boxed because TOKEN_USER points at the SID behind it in the same buffer.
pub(super) struct User(Box<[usize; 64]>);

impl User {
    pub fn current() -> Result<Self> {
        let mut buffer = Box::new([0usize; 64]);
        // SAFETY: query only our own token into an aligned, writable buffer.
        let read = unsafe {
            let mut raw = null_mut();
            ensure!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) != 0,
                "Could not identify the Windows account"
            );
            let _token = OwnedHandle::from_raw_handle(raw);
            GetTokenInformation(
                raw,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size_of_val(&*buffer) as u32,
                &mut 0,
            )
        };
        ensure!(read != 0, "Could not identify the Windows account");
        Ok(Self(buffer))
    }

    fn sid(&self) -> PSID {
        // SAFETY: current() filled the buffer with a TOKEN_USER.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    pub fn text(&self) -> Result<String> {
        let mut text = null_mut();
        // SAFETY: Windows allocates the NUL-terminated string. Copy and free it.
        unsafe {
            ensure!(
                ConvertSidToStringSidW(self.sid(), &mut text) != 0,
                "Could not identify the Windows account"
            );
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(sid)
        }
    }
}

/// Whether anyone else can sign in. A folder open to every user is harmless on
/// a PC with one account. Assume others exist whenever that can't be ruled out.
fn shared_pc(user: &User) -> bool {
    const DISABLED: u32 = 2;
    const NORMAL_ACCOUNTS: u32 = 2;
    const ADMINISTRATOR: u32 = 500;
    const DOMAIN: i32 = 3;
    let Some(id) = user.text().ok().and_then(|sid| {
        let local = sid.strip_prefix("S-1-5-21-")?;
        local.rsplit('-').next()?.parse::<u32>().ok()
    }) else {
        return true;
    };
    let cloud = LOCAL_MACHINE
        .open(r"SYSTEM\CurrentControlSet\Control\CloudDomainJoin\JoinInfo")
        .and_then(|key| Ok(key.keys()?.next().is_some()))
        .unwrap_or(false);
    // SAFETY: Windows allocates both buffers. Each is read within its reported
    // length and freed once.
    unsafe {
        let (mut name, mut status) = (null_mut(), 0);
        let joined = NetGetJoinInformation(null(), &mut name, &mut status) != 0 || status == DOMAIN;
        if !name.is_null() {
            NetApiBufferFree(name.cast());
        }
        if cloud || joined {
            return true;
        }
        let (mut buffer, mut read, mut total) = (null_mut(), 0, 0);
        let code = NetUserEnum(
            null(),
            20,
            NORMAL_ACCOUNTS,
            &mut buffer,
            u32::MAX,
            &mut read,
            &mut total,
            null_mut(),
        );
        if buffer.is_null() {
            return true;
        }
        let users = std::slice::from_raw_parts(buffer.cast::<UserInfo20>(), read as usize);
        let only_user = code == 0
            && users.iter().any(|u| u.id == id)
            && users
                .iter()
                .all(|u| u.id == id || u.id == ADMINISTRATOR || u.flags & DISABLED != 0);
        NetApiBufferFree(buffer.cast());
        !only_user
    }
}

/// An account removed with an earlier Windows installation can't sign in.
fn exists(sid: PSID) -> bool {
    let (mut name, mut domain, mut kind) = (0, 0, 0);
    // SAFETY: a size query without output buffers.
    unsafe {
        LookupAccountSidW(
            null(),
            sid,
            null_mut(),
            &mut name,
            null_mut(),
            &mut domain,
            &mut kind,
        ) != 0
            || GetLastError() != ERROR_NONE_MAPPED
    }
}

/// # Safety
/// Both must point at valid SIDs.
unsafe fn outsider(sid: PSID, user: PSID, exists: fn(PSID) -> bool) -> bool {
    const SERVICE: u32 = 80;
    unsafe {
        if EqualSid(sid, user) != 0
            || [
                WinLocalSystemSid,
                WinBuiltinAdministratorsSid,
                WinCreatorOwnerSid,
                WinCreatorOwnerRightsSid,
            ]
            .iter()
            .any(|&kind| IsWellKnownSid(sid, kind) != 0)
        {
            return false;
        }
        // Services such as TrustedInstaller are set up by administrators. App
        // packages need the user's own access as well.
        let trusted = match (*GetSidIdentifierAuthority(sid)).Value {
            [0, 0, 0, 0, 0, 5] => {
                *GetSidSubAuthorityCount(sid) > 1 && *GetSidSubAuthority(sid, 0) == SERVICE
            }
            [0, 0, 0, 0, 0, 15] => true,
            _ => false,
        };
        !trusted && exists(sid)
    }
}

/// Deny entries are ignored, so an unusual list can only refuse too much.
///
/// # Safety
/// The pointers must belong to one valid security descriptor and a valid SID.
unsafe fn exposed(
    owner: PSID,
    list: *const ACL,
    rights: u32,
    user: PSID,
    exists: fn(PSID) -> bool,
) -> bool {
    const ALLOW: u8 = 0;
    const ALLOW_CALLBACK: u8 = 9;
    unsafe {
        // Without a list, everyone has full access.
        if list.is_null() || owner.is_null() || outsider(owner, user, exists) {
            return true;
        }
        (0..u32::from((*list).AceCount)).any(|index| {
            let mut entry = null_mut();
            if GetAce(list, index, &mut entry) == 0 {
                return true;
            }
            let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
            let header = (*entry).Header;
            matches!(header.AceType, ALLOW | ALLOW_CALLBACK)
                && u32::from(header.AceFlags) & INHERIT_ONLY_ACE == 0
                && (*entry).Mask & rights != 0
                && outsider((&raw mut (*entry).SidStart).cast(), user, exists)
        })
    }
}

fn exposed_path(path: &Path, rights: u32, user: &User) -> Result<bool> {
    let name = wide(path);
    let (mut owner, mut list, mut descriptor) = (null_mut(), null_mut(), null_mut());
    // SAFETY: owner and list point into the descriptor, which is freed last.
    unsafe {
        let code = GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut list,
            null_mut(),
            &mut descriptor,
        );
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32))
                .with_context(|| format!("Could not check who can change {}", path.display()));
        }
        let result = exposed(owner, list, rights, user.sid(), exists);
        LocalFree(descriptor);
        Ok(result)
    }
}

fn rights(depth: usize, path: &Path) -> u32 {
    match depth {
        0 => FILE,
        1 => FOLDER,
        _ if path.parent().is_none() => ROOT,
        _ => PARENT,
    }
}

/// Check the file, its folder and every folder above, which could be renamed.
pub(super) fn check(exe: &Path) -> Result<()> {
    let user = User::current()?;
    if !shared_pc(&user) {
        return Ok(());
    }
    let real = exe.canonicalize()?;
    for path in [exe, real.as_path()] {
        for (depth, part) in path.ancestors().enumerate() {
            ensure!(
                !exposed_path(part, rights(depth, part), &user)?,
                "Other accounts on this PC can change {}, so VectorPanel won't run from there \
                 as administrator. Move VectorPanel to a folder only you can change, such as \
                 one in your user folder, and try again.",
                part.display().to_string().trim_start_matches(r"\\?\")
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{super::broker::PrivateAccess, *};
    use windows_sys::Win32::Security::{GetSecurityDescriptorDacl, GetSecurityDescriptorOwner};

    const OTHER: &str = "S-1-5-21-1-2-3-1002";

    fn open(owner: &str, list: &str, rights: u32) -> bool {
        let user = User::current().unwrap();
        let me = user.text().unwrap();
        let owner = owner.replace("ME", &me);
        let list = list.replace("ME", &me);
        let access = PrivateAccess::new(&format!("O:{owner}D:{list}")).unwrap();
        let descriptor = access.descriptor();
        let (mut owner, mut list) = (null_mut(), null_mut());
        unsafe {
            assert_ne!(
                GetSecurityDescriptorOwner(descriptor, &mut owner, &mut 0),
                0
            );
            assert_ne!(
                GetSecurityDescriptorDacl(descriptor, &mut 0, &mut list, &mut 0),
                0
            );
            exposed(owner, list, rights, user.sid(), |_| true)
        }
    }

    #[test]
    fn a_folder_of_the_user_is_accepted() {
        let own = "(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;ME)";
        for rights in [FILE, FOLDER, PARENT, ROOT] {
            assert!(!open("ME", own, rights));
            // Reading, and entries that only apply to new children, are fine.
            let read = format!("{own}(A;;0x1200a9;;;BU)(A;OICIIO;FA;;;AU)");
            assert!(!open("BA", &read, rights));
        }
        let installer = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
        assert!(!open(
            installer,
            &format!("(A;;FA;;;{installer})(A;;FA;;;S-1-15-2-1)"),
            PARENT
        ));
    }

    #[test]
    fn access_for_other_accounts_is_refused() {
        // Windows grants this on the folders of a new data drive.
        let modify = "(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;AU)";
        for rights in [FILE, FOLDER, PARENT] {
            assert!(open("ME", modify, rights));
        }
        // A drive itself can't be renamed, and new folders beside ours are fine.
        assert!(!open("BA", modify, ROOT));
        assert!(!open("BA", "(A;;0x6;;;AU)", PARENT));
        assert!(open("BA", "(A;;0x2;;;AU)", FOLDER));
        assert!(open("BA", "(A;;0x40;;;WD)", ROOT));
        assert!(open("BA", &format!("(A;;WD;;;{OTHER})"), PARENT));
        assert!(open(OTHER, "(A;;FA;;;ME)", FILE));
        assert!(open("ME", "NO_ACCESS_CONTROL", ROOT));
    }

    #[test]
    fn each_level_is_checked_for_what_matters_there() {
        let all: Vec<_> = Path::new(r"D:\Apps\VectorPanel\vector-panel.exe")
            .ancestors()
            .enumerate()
            .map(|(depth, path)| rights(depth, path))
            .collect();
        assert_eq!(all, [FILE, FOLDER, PARENT, ROOT]);
    }

    #[test]
    fn the_current_account_and_program_can_be_checked() -> Result<()> {
        let user = User::current()?;
        assert!(user.text()?.starts_with("S-1-"));
        assert!(exists(user.sid()));
        shared_pc(&user);
        // The answer depends on where the tests were built.
        let _ = check(&std::env::current_exe()?);
        Ok(())
    }
}
