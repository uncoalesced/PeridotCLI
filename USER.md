# User Profile (`USER.md`)

Peridot loads `<workspace>/USER.md` (or `~/.prdt/USER.md` as a global fallback, capped at 4 KB) into the agent's context so it respects your engineering preferences without repeating them every session.

- Keep answers concise, technical, and grounded in observed files and tool output.
- Prefer small, exact edits over broad rewrites.
- Never write plain-text API keys into config files, sessions, or source code.
