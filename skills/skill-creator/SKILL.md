---
name: skill-creator
description: Author concise, validated SKILL.md modules for Peridot CLI with clear triggers and steps.
targets: both
---

# Creating Peridot Skills

Follow these rules when creating or updating a skill in `skills/<name>/SKILL.md` or `~/.prdt/skills/<name>/SKILL.md`:

1. **Frontmatter format:**
   - Required fields: `name` (lowercase ASCII `a-z`, `0-9`, `-`, `_`) and `description` (`<= 80` chars so it fits tight local prompt budgets).
   - Optional field: `targets` (`both`, `local`, or `cloud`).
2. **Keep instructions concrete:**
   - State exact conditions, tool workflows, commands, and verification steps in `< 12 KB`.
   - Never embed API keys, tokens, private paths, or invisible Unicode control characters.
   - Write in plain, direct engineering language without marketing fluff or em dashes.
3. **Register & test:** Use `skill_manage` (or edit the file inside `skills/`), then reload or verify via `/skills` that the summary renders cleanly.
