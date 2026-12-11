---
name: git-commit
description: Draft concise Conventional Commit messages and stage/review diffs safely without destructive git commands.
targets: both
---

# Safe Git Commit Workflow

1. Inspect `git status` and `git diff --stat` (never commit untracked `.env`, build artifacts, or scratch files).
2. Follow Conventional Commits (`feat:`, `fix:`, `docs:`, `refactor:`, `test:`) with an imperative subject <= 50 chars.
3. Include a brief body explaining **why** only when the diff alone does not make it obvious.
4. Never run destructive git commands (`reset --hard`, `push --force`, `clean -fd`) unless explicitly requested.
