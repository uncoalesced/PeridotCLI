---
name: verification-before-completion
description: Require fresh observed command output before claiming fixed, passing, or done.
targets: both
---

# Verification Before Completion

Never assert a task is fixed, passing, built, or complete without fresh evidence from this session:
1. Identify the exact verification command(s) proving the claim.
2. Run them and read full exit status plus summary output (warnings, passed, failed, ignored).
3. If a check did not run or cannot run locally, state `not tested` and the exact reason.
4. Quote exact observed results; never extrapolate partial checks to whole-suite claims.
