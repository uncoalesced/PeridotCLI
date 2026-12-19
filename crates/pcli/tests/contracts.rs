// Engineered by uncoalesced
//! CLI & event contract snapshot tests (inspired by `anarlog` contract snapshots).

use std::process::Command;

#[test]
fn cli_help_and_version_contract_snapshot() {
    let bin = env!("CARGO_BIN_EXE_peridot");

    let out = Command::new(bin)
        .arg("--help")
        .env("NO_COLOR", "1")
        .output()
        .expect("run peridot --help");
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    for required in ["setup", "doctor", "exec", "memory"] {
        assert!(
            combined.contains(required),
            "CLI contract missing '{required}' in:\n{combined}"
        );
    }

    // Subcommand unknown check must fail cleanly (non-zero exit).
    let bad = Command::new(bin)
        .arg("definitely-not-a-subcommand")
        .env("NO_COLOR", "1")
        .output()
        .expect("run unknown subcommand");
    assert!(!bad.status.success(), "unknown subcommand must exit non-zero");
}
