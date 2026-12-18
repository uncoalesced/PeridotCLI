# Privacy Policy

**Effective date:** December 11, 2026  
**Project:** Peridot CLI (`peridot`, `prdt`, `pmem-mcp`)  
**Maintainer:** `uncoalesced` (`uncoalesced@gmail.com`)

## 1. Plain Summary

Peridot CLI collects zero telemetry. There are no analytics SDKs, no crash uploaders, no usage pings, no install identifiers, and no background update checks anywhere in the codebase.

When you run Peridot CLI against a local model engine (`llama-server` or `strata-poly`) or set `[cloud] enabled = false`, zero bytes leave your machine. Outbound network connections happen only when you choose a cloud LLM provider (`nim`, `anthropic`, `openai`, `gemini`, or a custom `[providers.*]` entry) or explicitly run `/skills install` / `peridot skills install`.

Because every crate in the workspace builds strictly on Rust `std` with zero `crates.io` dependencies (`Cargo.toml`), you can audit every network call in one directory (`crates/llm/src/`).

---

## 2. Zero Telemetry Guarantee

Our zero-telemetry stance is enforced in code rather than only by policy:

- **Zero background phone-home:** Starting `peridot`, running `peridot exec`, indexing a repository with `pmem`, or invoking `pmem-mcp` opens zero sockets unless executing a model turn or querying `/model <provider>` for a configured provider.
- **No unique machine or user identifiers:** Peridot does not read hardware serials, MAC addresses, OS advertising IDs, or usernames for tracking. Project hashes inside `~/.prdt/memory/projects.txt` (`crates/pmem/src/root.rs`) are deterministic 16-hex SHA-256 prefixes of canonical folder paths stored only on your disk.
- **Zero dependency telemetry:** With no external crate graph in `Cargo.toml`, no transitive library can inject telemetry, Sentry hooks, or telemetry environment checks at compile time or runtime.
- **Offline self-check:** Running `peridot doctor` prints the active telemetry status and verifies `[cloud] enabled` and loopback configuration without hitting external endpoints.

---

## 3. 100% On-Device Mode (`llama-server` and `strata-poly`)

When running locally with `--provider llama-server` or `--provider strata-poly` (or when `[cloud] enabled = false` is set in `config.toml`):

1. **Loopback enforcement in Rust:** `llm::http::check_local_url` (`crates/llm/src/http.rs`) rejects every local engine URL except plain `http://127.0.0.1:<port>`. Hostnames such as `0.0.0.0`, remote LAN IPs, or external hosts are refused before a socket is opened.
2. **Direct TCP without system proxies:** Local inference requests use `std::net::TcpStream` straight to `127.0.0.1` (`http::post_loopback`, `http::get_loopback`, `http::check_health`), bypassing external HTTP proxy variables.
3. **Cold-offload isolation:** Even when `/model <provider>` or Tab completion inspects models for a local engine, it queries only `http://127.0.0.1:<port>/v1/models`. If `[cloud] enabled = false`, `llm::models::list_models` and `llm::provider` return an immediate error for all cloud providers before spawning `curl`.
4. **Local memory and learning stay local:** `pmem` code indexing, BM25 ranking, Personalized PageRank, `.pmd` verification, `HEART.md`, `MIND.md`, `USER.md`, `.usage.json`, and `sessions/*.jsonl` execute locally with zero remote embedding APIs and zero external databases.

---

## 4. When Data Leaves Your Device (Cloud API Boundary)

Data leaves your computer only under two explicit user actions:

### 4.1 Cloud LLM Inference and Live Model Listing

If you enable cloud execution (`[cloud] enabled = true`) and supply an API key (`NVIDIA_API_KEY`, `NIM_API_KEY`, `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, or custom `[providers.<name>] env_key`), Peridot transmits HTTPS requests directly to your configured provider endpoint (`api.anthropic.com`, `api.openai.com`, `generativelanguage.googleapis.com`, `integrate.api.nvidia.com`, or a custom `https://` `base_url`):

- **Chat turns (`POST`):** System prompt (`HEART.md`, frozen `MIND.md` snapshot, workspace `AGENTS.md`, `USER.md`, filtered skill catalog summaries), active conversation history, tool schemas, effort/thinking configuration, and outputs returned by tools during that session.
- **Model listing (`GET`):** When you run `/model <provider>` or Tab-complete `/model <provider> `, Peridot sends one read-only `GET /v1/models` (or `/v1beta/models` for Gemini) with your API key header to retrieve current model IDs and thinking capability flags, then caches that list in RAM for the rest of the session.
- **Transport security:** `llm::http::check_cloud_url` requires `https://` (allowing `http://` only for `127.0.0.1` loopback tests or local proxies) and rejects URLs containing embedded `user:pass@` credentials or control characters. Requests pass through the OS `curl` / `curl.exe` binary via `--config -` on stdin (`-q` ignores `.curlrc`) so headers and keys never appear in process argument lists (`ps`, Task Manager, `/proc`) or shell history.
- **Hybrid delegation (`local_model` tool):** When a cloud orchestrator invokes `local_model`, only the focused subtask prompt is sent locally over `127.0.0.1` to your GGUF model, keeping heavy file reads on your machine while sending only the condensed local result back to the cloud turn if needed.

Once a prompt or tool output is sent to a third-party cloud API, that data is governed by the privacy policy and data retention terms of the API provider and tier you selected.

### 4.2 Community Skill Installation

Running `/skills install <owner/repo>` or `peridot skills install <owner/repo>` runs `git clone --depth 1` against GitHub (HTTPS only, normalized by `setup::normalize_github_repo_url`) into `~/.prdt/tmp/`, rejects symlinks and secret shapes, strips invisible Unicode override characters, copies `SKILL.md` files into `~/.prdt/skills/`, and deletes the temporary clone.

---

## 5. Secrets, Keys, and File Protection

Peridot separates credentials and secrets from persistent storage, prompts, and child processes:

- **No plaintext keys in config or memory files:** `home::write_config` (`crates/pcli/src/home.rs`) refuses config keys matching `*api_key*`, `*secret*`, or `*token*` (aside from numeric limits `max_tokens` and `small_bypass_tokens`). `PersonaStore::mutate` (`crates/agent/src/learning.rs`) and `install_skills_from_github` (`crates/pcli/src/setup.rs`) reject strings matching key formats (`sk-`, `sk-ant-`, `nvapi-`, `AIza`, `ghp_`, `github_pat_`, `-----BEGIN `, `Bearer `).
- **Masked key input:** During `peridot setup`, secret prompts turn terminal echo off (`ENABLE_ECHO_INPUT` on Windows, `termios` `ECHO` on Unix).
- **Subprocess scrubbing:** Every `bash`, `verify`, `lsp`, and `mcp` child process removes `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `NVIDIA_API_KEY`, `NIM_API_KEY`, plus any custom `env_key` defined in `config.toml` before spawning (even if listed in `pass_env`).
- **Secret file protection (`[tools] protect_secrets = true`):** `tools::is_secret_file` gates reads, edits, `grep`, reversible file checkpoints, and `.pmd` anchors targeting `.env`, `*.pem`, `*.key`, `*.pfx`, `*.p12`, `*.keystore`, `*.jks`, `id_rsa*`, `id_ed25519*`, `id_ecdsa*`, `.netrc`, `_netrc`, `.npmrc`, `.pypirc`, `credentials`, `credentials.json`, and `.git-credentials` (normalizing Windows Alternate Data Streams like `x.pem::$DATA` and trailing dots).
- **Redacted flight recorder & error scrubbing:** `llm::redact`, `redact_secret_shapes`, and `redact_with_env_secrets` mask API keys and token-shaped secrets in error messages, `Display`/`Debug` output, `<data_dir>/traces/*.trace.jsonl` entries, and `peridot trace --export`.

---

## 6. Workspace Trust, `/permissions`, and `/access`

Untrusted repositories can hold malicious instructions or unsafe scripts, so Peridot gates execution at three layers:

1. **Folder Trust Prompt:** Launching `peridot` in an untrusted workspace directory (other than your home directory) prompts `Yes, I trust this folder` vs `No, exit` (default `No, exit`) before loading workspace `AGENTS.md`, project skills, or local engines. Trusted directories are recorded in `~/.prdt/trusted_workspaces.txt`.
2. **`/permissions` (Agent Workflow Mode):**
   - `plan`: Explores read-only and blocks writes, edits, and shell execution.
   - `manual`: Asks before every edit, file write, and shell command.
   - `accept-edits`: Auto-approves edits inside attached workspace roots; shell commands defer to `/access`.
   - `auto`: Auto-approves workspace edits while keeping `/access` gates for shell and external files.
3. **`/access` (Local Shell and Filesystem Reach):**
   - `strict`: Requires confirmation before every write and shell command (overrides looser `/permissions`).
   - `auto`: Auto-allows unchained read-only inspection commands (`ls`, `pwd`, `git status`, `git diff`, `cargo check`) while asking on writes outside safe bounds or state-changing shell commands.
   - `full`: Unrestricted local shell and filesystem access when paired with `auto` or `accept-edits` permissions.

---

## 7. Data Stored on Your Device and Deletion Controls

All persistent Peridot state lives inside two user-visible locations:

1. **Global Peridot Home (`~/.prdt` or `%USERPROFILE%\.prdt`, overridable with `PERIDOT_HOME`):**
   - `config.toml`: Non-secret settings, provider defaults, favorites, UI theme, and permissions.
   - `HEART.md`: Optional user behavior prompt.
   - `USER.md`: Optional user role/preferences (`1,400` chars in learning store, `4 KB` prompt cap).
   - `memories/MIND.md`: Cross-project instincts (`2,200` char cap).
   - `skills/` and `skills/.usage.json`: User and agent skills plus local usage counters.
   - `plugins/`: Local plugin manifests (`<plugins_dir>/<name>/plugin.json`); disabled by default unless `[plugins.<name>] enabled = true` in `config.toml`, with plugin MCP servers always requiring `Ask` approval.
   - `checkpoints/<id>/`: Local reversible file snapshots written by `write`/`edit` (secret files matching `is_secret_file` are recorded as `secret_skipped` without copying file contents).
   - `traces/<run-id>.trace.jsonl`: Opt-in (`[trace] enabled = false` default) local flight recorder trace files stored outside `sessions/`, redacted for secret shapes and `ctx.secret_vars` on write and export.
   - `sessions/*.jsonl`: Local conversation logs (`Disable with [sessions] enabled = false`).
   - `trusted_workspaces.txt`: List of directories you trusted.
2. **Per-Repository State (`<repo>/.peridot/`):**
   - `.peridot/memory/`: Symbol graph, BM25 index, `.pmd` summaries, `facts.jsonl`, `ledger.txt`, and `history.jsonl` provenance log.
   - `.peridot/ensure-gitignore.sh` & `.peridot/.gitignore_done`: Created on first `pmem` initialization to append `.peridot/` once at the bottom of your repository's `.gitignore` so local indexes are not committed accidentally.

### Inspecting, Exporting, or Deleting Your Data

- Inspect current paths and state: run `peridot config` and `peridot doctor`.
- Export a session transcript inside your workspace: `/export session.json`.
- Clear active session memory: `/new` or delete `~/.prdt/sessions/*.jsonl`.
- Delete cross-project learning or all local state: remove `~/.prdt/memories/MIND.md`, `~/.prdt/USER.md`, or the entire `~/.prdt/` directory (and `<repo>/.peridot/` inside any repository). No remote account deletion step is needed because no remote account or cloud profile is stored by Peridot CLI.

---

## 8. Contact

Questions, bug reports, or privacy audit requests about Peridot CLI can be sent to:

```text
uncoalesced@gmail.com
```
