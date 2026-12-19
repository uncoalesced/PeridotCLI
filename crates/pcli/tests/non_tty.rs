// Engineered by uncoalesced
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn non_tty_tui_handles_piped_help_and_exit() {
    let base = tools::test_scratch_dir("non_tty_tui_fallback");
    let _ = fs::remove_dir_all(&base);
    let home = base.join("prdt_home");
    let ws = base.join("ws");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&ws).unwrap();
    fs::write(
        home.join("config.toml"),
        "[defaults]\nprovider = \"llama-server\"\n[ui]\nreduced_motion = true\n",
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_peridot"))
        .args(["tui", "--cd"])
        .arg(&ws)
        .env("PERIDOT_HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin.write_all(b"/help\nexit\n").unwrap();
    }

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "non-TTY tui exited with {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains("Peridot Interactive Commands"),
        "expected help output on stdout, got:\n{stdout}"
    );
    let _ = fs::remove_dir_all(&base);
}
