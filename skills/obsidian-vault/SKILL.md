---
name: obsidian-vault
description: Work safely with Obsidian vaults, YAML frontmatter, and wikilinks.
targets: both
---

# Obsidian Vault Notes

1. Inspect `AGENTS.md`, `README.md`, and `STATUS.md` at the vault root before writing or moving notes.
2. Preserve existing note history: never delete files or strip entries unless explicitly asked; mark superseded decisions **Superseded** in place.
3. Use path-qualified wikilinks (`[[Project/STATUS]]`, `[[Project/HANDOFF_...]]`) whenever note names can collide across folders.
4. Keep YAML frontmatter valid (`tags`, `aliases`, `created` in local/IST format) and use clean GFM / Obsidian callouts (`> [!NOTE]`, `> [!IMPORTANT]`, `> [!WARNING]`) sparingly without nesting.
5. Prefer creating a new dated note or handoff and linking it over bloating an old status file.
