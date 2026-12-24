# Changelog

## v0.1.1 (2026-12-24)

- **Prompt caching:** Anthropic requests now ask for caching, so a long session re-reads its history at a fraction of the price. Turn it off with `enabled = false` under `[cache]`.
- Task guidance now travels with each prompt instead of in the system prompt, and the reuse map is built once per session, so the cached part stays the same between prompts.
- Old tool outputs are pruned 8 at a time on cloud providers, one at a time on local models as before, and not at all on Anthropic with caching on. Long Anthropic sessions hold more context until `/compact`. Claude 4.5 and older have a smaller context window and are still pruned 8 at a time.
- **Fixed:** `/compact` keeps the history and shows an error when the summary comes back empty or cut off. Before, that summary replaced the conversation.
- **Usage:** `input` now means every prompt token on every provider. On Anthropic it used to leave out cached tokens. `cache_write` is new.
- **Anthropic thinking:** Claude 4.6 and later now get `thinking: {type: "adaptive"}`. Peridot sent a token budget, which Claude 4.7 and later reject. Claude 4.5 and older no longer get an effort level, which most of them reject, and `fast` now asks newer models for low effort instead of leaving them at their default.
- On models that tie thinking to the earlier conversation (5.5 and later), Peridot asks the API to drop blocks that no longer match instead of failing the request after `/compact`, a resume or tool-output pruning.
- **Security (Agent Wire):** the private-address guard now runs on every redirect. Before, `curl` followed redirects on its own, so a web page could send `wire_read`, `wire_feed`, `wire_search` or `wire_cite` to loopback, a local network or a cloud metadata address. Affects v0.1.0 with `[wire] enabled = true`.
- **Security (Agent Wire):** three URL forms no longer slip past the same guard: a private address with a query or fragment but no path (`http://127.0.0.1?x`), curl's `{}` and `[]` patterns in the host, and percent-encoded Unicode digits or dots that curl turns into a private address.
- **Security (Agent Wire):** the guard now also checks what a hostname resolves to, on the first URL and on every redirect. Before, a public name whose DNS record pointed at loopback, a local network or a cloud metadata address was let through. If any address is private the request is refused, and `curl` may connect only to the addresses that were checked. Affects v0.1.0 with `[wire] enabled = true`.
- Behind an HTTP proxy, Agent Wire still refuses names that local DNS resolves to a private address, and still works when local DNS cannot resolve the name. The proxy does its own lookup, which Peridot cannot check.
- VPNs and ad blockers that answer DNS with reserved addresses (such as `198.18.0.0/15` or `0.0.0.0`) now make Agent Wire refuse those names. `allow_private = true` under `[wire]` turns the whole private-address guard off.
- Redirect chains stop after 8 hops.
- **New CLI identity:** Peridot CLI has its own logo (`assets/logos/`): the Peridot gem as a frame around a terminal screen with a lime `>_` prompt, plus a `PERIDOT CLI` wordmark. The app keeps the solid gem with the gold core.
- **New startup banner:** the ANSI-shadow wordmark and slash-drawn gem are replaced by half-block art that uses no ambiguous-width glyphs, so it lines up in every monospace font. Terminals under 76 columns get a one-line banner instead of a wrapped one.
- **Fixed:** the banner blink never ran when a startup tip or a wrapped status line was shown, because the gem's row was computed before they scrolled the screen.
- **Changed:** the `peridot setup` and `peridot onboarding` headers are plain lines headed `>_ PERIDOT CLI`; the setup box had rows of different widths.
- **Release archives:** the downloads now include the `skills` and `scripts` folders, which the v0.1.0 archives left out.
- **Fixed:** the Windows installer copies the bundled skills to `~/.prdt/skills`, where Peridot looks for them, when it installs from a release download.
- **Fixed:** `pmem-mcp` compiles on Rust 1.77, the declared minimum. CI now builds with 1.77 on every pull request.
- **Fixed:** the MCP server and client report the real Peridot version instead of a fixed `0.1.0`.

## v0.1.0 (2026-12-19)

- **Zero-dependency Rust workspace:** 7 offline crates (`pjson`, `llm`, `tools`, `agent`, `pmem`, `pmem-mcp`, `pcli`) with zero `crates.io` dependencies, MSRV `1.77+`, and hardcoded zero telemetry.
- **256-scenario preprompt engine & Ponytail discipline:** Sub-100ms local prompt assembly across global/local/cloud splits and 256 situational scenarios, plus built-in Ponytail coding discipline (`off | lite | full | ultra | review | audit`) and `rea` binary inspection.
- **Full-spectrum hardware profiler & orchestration (2 GB Edge -> 1 TB+ ClusterUltra):** Automatic RAM/VRAM/unified-memory/GPU profiling saved to `~/.prdt/hardware.json`, multi-instance local pools (`-np`, `[engine.instances.<name>]`), bidirectional local <-> cloud `delegate` and Kahn-validated parallel `subagent` DAGs, and Hugging Face + Hugging Bay hub (`peridot models recommend|search|pull`, including `--uncensored`/`--abliterated` and arbitrary model IDs with zero censorship).
- **Complete media suite (`sd-server` / `sd-cli` / OpenVideoHarness / `cinetic`):** Diffusion ON by default with opt-out during `peridot setup`, native async video jobs, chunked HTTP decoding, cloud image request builders, and `peridot media` subcommands.
- **Native zero-dep Agent Wire (`wire_*`):** Opt-in pure Rust `std` + `pjson` + `curl` live internet access (`wire_search`, `wire_feed` for reddit/hn/github/arxiv/rss, `wire_read`, `wire_cite`, `wire_run` Code Mode) with SSRF guard, stealth-Unicode & hidden-HTML sanitization, `UNTRUSTED_DATA` spotlight envelopes, and automatic disablement when `[cloud] enabled = false`.
- **Checkpoints, verification gate, flight recorder, arena, LSP & MCP:** SHA-256 checkpoints (`/checkpoints`, `/diff`, `/restore`, `/undo --changes`), default-FAIL verification gate (`peridot verify`), opt-in secret-scrubbed flight recorder, RAII worktree model arena (`peridot arena`), Content-Length LSP adapter, and newline JSON-RPC MCP client.
- **Multimodal paste chips, macOS ergonomics, themes & HTML export:** Claude CLI-style `[Pasted text #N]` / `[Image #N]` chips (2 MiB cap, `Up`-arrow inline inspect/edit), `Alt+V` / `Option+V` clipboard image paste (Win32 `CF_PNG`/`CF_DIB` + pure-`std` PNG encoder; macOS `pngpaste`/Finder/`osascript`; Linux `wl-paste`/`xclip`), bracketed paste & Kitty CSI-u macOS shortcuts, **`Sandy Shores`** cream light mode, 5-hex **`/theme custom`** builder (`~/.prdt/themes/`), and self-contained `/export --html`.
- **Split `peridot setup` vs `peridot onboarding`, contextual `/tips`, 52 skills & installers:** Keyboard-only `pick_many` checkbox selector, expanded 12-role profile, default-ON `/tips` (`/tip off|disable`), **52 bundled `SKILL.md` modules**, and `<= 10`-click platform-specific installers (`install.ps1`, `install.cmd`, `install-linux.sh`, `install-macos.sh`, `install-termux.sh`, `install.sh` via `uncoalesced.com` + GitHub raw fallback).
- **100% on-device learning & project memory (`pmem` + `pmem-mcp`):** `HEART.md`, `MIND.md`, `USER.md`, `.usage.json` skill curation, structural + git co-change indexing, BM25 + PageRank RRF recall, verified `.pmd` modules, and stdio JSON-RPC MCP server.
- **Accessibility controls:** `NO_COLOR`, `TERM=dumb`, `PERIDOT_NO_BLINK`, `REDUCE_MOTION`, `[ui] reduced_motion`, and piped non-TTY fallbacks.
