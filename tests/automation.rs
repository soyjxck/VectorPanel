//! Test the real Windows GUI-subsystem executable over redirected pipes.
//! No live driver, game configuration, network or desktop is required.
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(args: &[&str], frames: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_vector-panel"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for frame in frames {
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if args[0] == "cli" {
        return vec![serde_json::from_slice(&output.stdout).unwrap()];
    }
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn cli_and_mcp_share_the_catalogue_and_never_require_a_tray() {
    let args = json!({"query":"CyBeRpUnK"});
    let cli = run(&["cli", "list_presets", "-"], std::slice::from_ref(&args));
    assert_eq!(cli[0]["items"][0]["game"], "cyberpunk-2077");
    assert_eq!(cli[0]["items"][0]["file_editing"], true);
    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":"preview","method":"tools/call","params":{"name":"list_presets","arguments":args}}),
    ];
    for (args, enabled) in [(&["mcp"][..], false), (&["mcp", "--review"][..], true)] {
        let replies = run(args, &messages);
        assert_eq!(replies.len(), 3);
        assert_eq!(
            replies[0]["result"]["serverInfo"]["version"],
            env!("CARGO_PKG_VERSION")
        );
        let tools = replies[1]["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|v| v["name"] == "capture_status"));
        assert!(tools.iter().any(|v| v["name"] == "hud_metrics"));
        for name in ["review_profile", "review_game", "review_capture"] {
            assert_eq!(tools.iter().any(|v| v["name"] == name), enabled);
        }
        assert_eq!(replies[2]["id"], "preview");
        assert_eq!(replies[2]["result"]["structuredContent"], cli[0]);
    }
}
