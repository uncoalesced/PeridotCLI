---
name: using-git-worktrees
description: Isolate parallel branches or risky changes cleanly in detached/feature git worktrees.
targets: both
---

# Using Git Worktrees

1. Keep the primary checkout clean on `main`.
2. Create feature worktrees on the project's scratch/data drive (never cluttering temp/system dirs) with `git worktree add -b <branch> <path> <base>`.
3. Verify the baseline test/check passes before applying edits.
4. Clean up merged worktrees only after confirming all changes are landed (`git worktree remove` + `git worktree prune`).
