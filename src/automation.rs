//! Stdio only. Each call reuses VectorPanel's existing readers. A write proposal
//! opens an independent review window, never an unattended driver operation.
mod proposal;
mod protocol;
mod tools;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, Read, Write},
    process::{Child, Command, Stdio},
};

const LIMIT: usize = 128 * 1024;
const USAGE: &str = "vector-panel.exe mcp [--review] | cli [--review] tools | cli [--review] <tool> [JSON or - for stdin]";

#[derive(Default)]
struct Session {
    review: bool,
    viewer: Option<Child>,
    initialized: bool,
}

impl Session {
    fn show(&mut self, request: &Value) -> Result<Value> {
        ensure!(
            self.review,
            "Start VectorPanel with --review to allow requests for interactive review."
        );
        if let Some(viewer) = self.viewer.as_mut() {
            ensure!(
                viewer.try_wait()?.is_some(),
                "Finish the current review first."
            );
        }
        let bytes = serde_json::to_vec(request)?;
        ensure!(bytes.len() <= LIMIT, "Review request too large");
        keep_own_pipes();
        let mut viewer = Command::new(env::current_exe()?)
            .arg("--review-stdin")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Could not open VectorPanel review")?;
        let result = viewer
            .stdin
            .take()
            .context("Missing review pipe")?
            .write_all(&bytes);
        self.viewer = Some(viewer);
        result?;
        Ok(
            json!({"status":"review_requested","message":"Only a person in the VectorPanel window can approve this. Check the settings again afterwards."}),
        )
    }
}

/// A child inherits every inheritable handle. The review window would hold the
/// caller's pipe open, and the caller would wait until that window closes.
fn keep_own_pipes() {
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation},
        System::Console::*,
    };
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: this only changes a flag on our own handles. It fails
        // harmlessly for a missing one.
        unsafe {
            SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0);
        }
    }
}

pub fn command() -> Option<i32> {
    let mut args = env::args_os().skip(1);
    let first = args.next()?;
    if first != "mcp" && first != "cli" && first != "--review-stdin" {
        return None;
    }
    if first == "cli" {
        use windows_sys::Win32::System::Console::*;
        // A GUI executable may inherit pipes, or no console at all.
        // Never replace the caller's redirected output.
        unsafe {
            if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
    let result = (|| -> Result<()> {
        if first == "--review-stdin" {
            ensure!(args.next().is_none(), "Unexpected review arguments");
            let request = read_object()?;
            return crate::ui::automation::review(&request);
        }
        let mut args = args
            .map(|s| {
                s.into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid argument"))
            })
            .collect::<Result<Vec<_>>>()?;
        let review = args.first().is_some_and(|s| s == "--review");
        if review {
            args.remove(0);
        }
        let mut session = Session {
            review,
            ..Default::default()
        };
        if first == "mcp" {
            ensure!(args.is_empty(), USAGE);
            return protocol::serve(&mut session, io::stdin().lock(), io::stdout().lock());
        }
        let result = match args.as_slice() {
            [] => json!({"usage":USAGE}),
            [name] if name == "tools" => json!({"tools":tools::list(review)}),
            [name] => tools::call(&mut session, name, &json!({}))?,
            [name, input] => {
                ensure!(input.len() <= LIMIT, "Input too large");
                let args = if input == "-" {
                    read_object()?
                } else {
                    serde_json::from_str(input)?
                };
                tools::call(&mut session, name, &args)?
            }
            _ => bail!(USAGE),
        };
        writeln!(io::stdout(), "{}", serde_json::to_string_pretty(&result)?)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = writeln!(io::stderr(), "{e:#}");
        Some(1)
    } else {
        Some(0)
    }
}

fn read_object() -> Result<Value> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "Input too large");
    let input: Value = serde_json::from_slice(&bytes)?;
    ensure!(input.is_object(), "Expected a JSON object");
    Ok(input)
}

pub(crate) use proposal::build as profile_plan;

pub(crate) fn saved_appearance() -> (bool, bool) {
    let prefs = crate::updater::data_dir()
        .ok()
        .and_then(|root| std::fs::read(root.join("settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .unwrap_or_default();
    (
        prefs["light_mode"] == true,
        prefs["app"]["liquid_glass"] != false,
    )
}
