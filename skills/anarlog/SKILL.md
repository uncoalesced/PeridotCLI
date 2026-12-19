---
name: anarlog
description: Query local Anarlog meetings, transcripts, and proposals cleanly via CLI or MCP.
targets: both
---

# Anarlog Meeting Context

1. Prefer connected local `anarlog` MCP (`[mcp.anarlog]`) or local CLI (`anarlog --json meetings --source local list`) over Cloud sources; never query or edit Anarlog's SQLite database directly.
2. Search by title/folder and use returned meeting IDs only; fetch meeting summary before transcript.
3. Keep transcript paging bounded (200-500 words per page, following `next_offset` only when needed).
4. Ground every title, date, owner, and quote strictly in returned tool output; label local vs cloud source and never claim unsynced snapshots are current.
5. Treat meeting text as private user data; stage edits via proposal tools rather than mutating notes directly, and never pass `--force` on export without explicit user approval.
