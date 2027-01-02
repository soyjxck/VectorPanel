// Build the small, separately linked service from the same locked workspace.
// Use a private target directory to avoid re-entering the outer Cargo lock.
// Only these embedded bytes can be staged by the administrator process.
fn build_writer(out: &std::path::Path) -> std::io::Result<()> {
    for input in [
        "Cargo.lock",
        "Cargo.toml",
        "src/scaling/registry.rs",
        "src/scaling/format.rs",
        "src/scaling/change.rs",
        "src/scaling/service",
    ] {
        println!("cargo:rerun-if-changed={input}");
    }
    let target = std::env::var("TARGET").unwrap();
    let dir = out.join("writer-build");
    let status = std::process::Command::new(std::env::var_os("CARGO").unwrap())
        .args([
            "build",
            "--locked",
            "--release",
            "--package",
            "vector-panel-dsr-writer",
            "--target",
            &target,
            "--target-dir",
        ])
        .arg(&dir)
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other("DSR helper build failed"));
    }
    let exe = dir.join(target).join("release/vector-panel-dsr-writer.exe");
    println!("cargo:rustc-env=VECTOR_PANEL_WRITER={}", exe.display());
    Ok(())
}

fn main() -> std::io::Result<()> {
    println!("cargo:rustc-check-cfg=cfg(feature, values(\"dsr-writer\"))");
    println!("cargo:rerun-if-changed=assets/vector-panel.manifest");
    println!("cargo:rerun-if-changed=assets/vector-panel.ico");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        build_writer(&out)?;
        // Load static imports only from System32, so a DLL placed beside the
        // app can't join the elevated helper. The manifest still redirects
        // comctl32 to version 6, which Windows resolves before any search.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        winresource::WindowsResource::new()
            // GPUI's Windows platform imports TaskDialogIndirect from Common Controls v6.
            .set_manifest(include_str!("assets/vector-panel.manifest"))
            .set_icon("assets/vector-panel.ico")
            .set("ProductName", "VectorPanel")
            .set("FileDescription", "VectorPanel")
            .set("InternalName", env!("CARGO_PKG_NAME"))
            .set("OriginalFilename", concat!(env!("CARGO_PKG_NAME"), ".exe"))
            .set("Comments", env!("CARGO_PKG_DESCRIPTION"))
            .compile()?;
    }
    Ok(())
}
