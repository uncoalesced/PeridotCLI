## Summary

Describe what this pull request changes and why.

## Related Issue

Closes #

## Changes Made

-

## Platform Tested

Check all environments where you built and ran the workspace tests:

- [ ] Windows (`x86_64` / `ARM64`)
- [ ] Linux
- [ ] macOS
- [ ] Android Termux

## Verification

Paste the command output summary from your local test run (with `PERIDOT_HOME` and `PERIDOT_TEST_SCRATCH` pointed to isolated temporary directories):

```text
cargo test --workspace
```

Checks not run on this machine (if any):

-

## Core Invariants Checklist

- [ ] **Zero external dependencies:** No `crates.io` crates were added to `Cargo.toml` or `Cargo.lock`.
- [ ] **Zero telemetry:** No analytics, install IDs, background update pings, or unprompted outbound requests were added.
- [ ] **Zero secrets on disk:** Credentials stay in environment variables and are never written to config, `MIND.md`, `USER.md`, or logs.
- [ ] **Accessibility:** Colorized terminal output honors `NO_COLOR` / `TERM=dumb`, and motion honors `PERIDOT_NO_BLINK` / `REDUCE_MOTION`.
- [ ] **Regression tests:** Added or updated tests covering any bug fix, parser change, or permission/security boundary.
