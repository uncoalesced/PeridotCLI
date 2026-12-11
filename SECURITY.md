# Security Policy

See [PRIVACY.md](PRIVACY.md) for the full data-flow, local loopback, cloud boundary, and on-device retention policy.

## Supported Versions

| Version | Supported |
|---|---|
| `0.1.x` | Yes |

## Threat Model

Peridot CLI runs directly on hardware you control (Windows, Linux, macOS, and Android Termux). We assume the host OS and terminal operator are trusted, while repositories, downloaded skills, memory entries, child subprocesses, and external API responses may contain hostile inputs or attempt credential leaks.

## Zero Telemetry and 100% On-Device Mode

Peridot CLI enforces hardcoded zero telemetry:

- No analytics, usage beacons, install IDs, crash uploads, or background version checks.
- No model catalog or dependency checks over the network on startup.
- Outbound network requests happen **only** when you explicitly invoke a cloud provider API or run `skills install <github-repo>`.
- When `[cloud] enabled = false` or using `--provider llama-server` / `strata-poly`, Peridot opens plain HTTP connections to `127.0.0.1` only (`llm::http::check_local_url`) and makes zero internet calls.

## Credential and Key Handling

- Cloud API keys (`NVIDIA_API_KEY`, `NIM_API_KEY`, `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, or custom `[providers.*] env_key`) stay in environment variables only.
- `home::write_config` refuses to write secret-like keys (`*api_key*`, `*secret*`, `*token*`, except `max_tokens` and `small_bypass_tokens`) to `config.toml`.
- `persona_memory` rejects entries matching common key/token prefixes (`sk-`, `sk-ant-`, `nvapi-`, `AIza`, `ghp_`, `github_pat_`, `-----BEGIN `, `Bearer `) before writing `MIND.md` or `USER.md`.
- Interactive key setup disables terminal echo (`ENABLE_ECHO_INPUT` off on Windows, POSIX `termios` `ECHO` off on Unix). On Unix, `peridot setup` prints an `export` line rather than writing plaintext keys into shell rc files.
- Cloud HTTPS requests pipe headers via `curl` / `curl.exe` `--config -` on stdin with control-character rejection (`' '..='~'`), keeping keys off command lines, process lists, and URLs.
- `llm::redact` strips active API keys from error output, and every `bash` subprocess strips all known and custom provider key env vars before spawning.

## Workspace, Filesystem, and Learning Boundaries

- **Permission modes:** `read-only` denies all writes and shell commands; `workspace-write` confines writes to up to `32` canonicalized roots (`tools::Ctx::resolve` checks existing ancestors to block symlink and junction escapes) and asks before `bash`, `persona_memory`, or `skill_manage`; `yolo` grants full access.
- **Secret file protection:** When `[tools] protect_secrets = true`, `tools::is_secret_file` gates `.env`, `*.pem`, `*.key`, `*.pfx`, `*.p12`, `*.keystore`, `*.jks`, `id_rsa*`, `id_ed25519*`, `id_ecdsa*`, `.netrc`, and `credentials*` (normalizing Windows ADS `::$DATA` and trailing dots/spaces), skips them during `grep`, and blocks them in `pmem` `.pmd` pointers.
- **Self-modification gate:** `[learning] write_approval = true` (default) requires explicit `[approve] [y/N]` confirmation before `persona_memory` or `skill_manage` writes to `~/.prdt/`.
- **Trojan Source and prompt hygiene:** `strip_invisible_unicode` strips zero-width and bidirectional override characters (`U+200B..U+200F`, `U+202A..U+202E`, `U+2060..U+206F`, `U+FEFF`, tag block) when loading `HEART.md`, `MIND.md`, `AGENTS.md`, and skills.
- **Executable memory stance:** `pmem` operates strictly with `kind=data` (no agent-authored script execution), validates `valid_session_id` (`[0-9a-f-]`, max 64 chars), and `pmem::root::path_is_under` normalizes `..` components before checking path boundaries.
- **GitHub skill import:** `normalize_github_repo_url` accepts only `owner/repo` or `https://github.com/owner/repo[.git]` without whitespace, shell metacharacters, or `..`.

## Session Transcript Caution

Session logs under `~/.prdt/sessions/*.jsonl` never store API keys or HTTP headers, but they do record prompts, replies, and tool output. If a tool reads sensitive project output, treat those session files with the same care as the workspace itself (or disable persistence with `[sessions] enabled = false`).

## Reporting a Vulnerability

Please report security issues privately before opening a public issue:

- Use GitHub **Private Vulnerability Reporting** on `uncoalesced/PeridotCLI`, or email:

```text
uncoalesced@gmail.com
```

Include reproduction steps, affected crate/file, proof-of-concept details, and OS/environment. We aim to acknowledge reports within 48 hours and coordinate a fix before public disclosure.
