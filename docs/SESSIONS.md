# Session Files

Peridot CLI saves each interactive `peridot` and `peridot exec` conversation in one JSONL file at `<data_dir>/sessions/<id>.jsonl`. By default `<data_dir>` is `~/.prdt` (`%USERPROFILE%\.prdt` on Windows, or `PERIDOT_HOME`), overrideable via `[defaults] data_dir`. Switch sessions off with `[sessions] enabled = false`.

## Session ID

`<unix seconds, hex>-<4 hex digits>`, for example `6b19a251-0340`. IDs accept only `0-9`, `a-f`, and `-` (up to `64` chars) so `--resume` and `pmem` session pointers cannot escape the sessions directory.

## Entries

Each line is one JSON object with:

| Field | Meaning |
|---|---|
| `id` | `e1`, `e2`, ... in file order |
| `parent` | ID of the entry this follows; `null` only on `meta` |
| `type` | `meta`, `user`, `assistant`, or `tool_results` |
| `provider` | Active provider kind (e.g. `llama-server`, `anthropic`) |

Fields by type:

- **`meta`** (always `e1`): `model`, `cwd`, `time` (unix seconds, UTC).
- **`user`**: `text`.
- **`assistant`**: `text`, `tool_calls` (`[{id, name, args}]`), and `raw` (provider response payload replayed verbatim for Anthropic thinking blocks and Gemini thought signatures).
- **`tool_results`**: `results` (`[{id, name, content, is_error}]`).

## Resume, Branch, and Offline Search

- `--resume <id>`: walks backward from the last line through `parent` to `meta`.
- `--resume <id>@<entry>`: walks from `<entry>` to `meta` and hangs new entries off `<entry>`, creating a branch without mutating earlier history.
- `raw` replays only when the entry's `provider` matches the active provider (stripped automatically on cross-provider fallback).
- The `session_search` tool searches `~/.prdt/sessions/*.jsonl` locally without external databases or network calls.

## Checkpoints, Context Budgeting, and Traces

- **Checkpoints (`<data_dir>/checkpoints/<id>/`):** Stored independently under a validated `checkpoint_id` (even when `[sessions] enabled = false`) so `/checkpoints`, `/restore <id>`, `/diff [id]`, and `/undo --changes` work across file edits without traversing or copying `is_secret_file` blobs.
- **Usage & `/context`:** Per-turn API token counts (`input`: every prompt token, cached or not; `output`; `cached_input`: read from the prompt cache; `cache_write`: written to it) are emitted via `Event::Usage` and tracked alongside `/context [budget|explain <section>]` section bytes and pruning statistics (`PruneStats`).
- **Prompt caching:** on by default for Anthropic (`[cache] enabled = true`). Switch it off for a proxy that rejects `cache_control`. With it on, old tool outputs are not pruned on Claude 4.6 and later; other cloud providers prune 8 at a time and local models one at a time.
- **Flight Recorder (`<data_dir>/traces/<run-id>.trace.jsonl`):** Stored in a sibling directory outside `sessions/` so `peridot sessions` and `session_search` stay clean. Disabled by default (`[trace] enabled = false`), scrubbed for secret shapes and `ctx.secret_vars` on both write and `peridot trace --export`.

## Privacy Note

Session files never store API keys or HTTP headers, but they do record prompts, replies, and tool output. Treat session logs like the workspace they came from.
