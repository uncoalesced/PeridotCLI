---
name: skill-creator
description: Author lean, trigger-focused, brand-clean SKILL.md modules for Peridot CLI.
targets: both
---

# Authoring Peridot Skills

Create or edit skills under `skills/<name>/SKILL.md` (repo) or `~/.prdt/skills/<name>/SKILL.md` (global):

1. **Frontmatter:**
   - Required: `name` (lowercase `a-z`, `0-9`, `-`, `_`) and `description` (`<= 80` chars, stating *when to trigger*, not summarizing internals).
   - Optional: `targets` (`both`, `local`, or `cloud`), `disable-model-invocation: true` (for user-invoked workflows so local 8 GB GPU prompts stay lean), `paths` (comma/semicolon globs).
2. **High-signal body (`< 12 KB`):**
   - Lead with exact steps, concrete tool calls, verification gates, and a short **Gotchas** section patched from real failures.
   - Put bulk reference tables under `references/`, templates under `templates/`, and deterministic scripts under `scripts/`.
   - Never embed API keys, private paths, remote telemetry URLs, invisible Unicode, or third-party harness branding.
3. **Evaluate before shipping:** Verify clean YAML frontmatter, run repo hygiene checks, test against one positive and one negative trigger case, and confirm `/skills` renders cleanly.
