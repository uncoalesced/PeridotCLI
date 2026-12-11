# Peridot Bundled Skills

Every folder in `skills/<name>/SKILL.md` is a portable, single-file workflow module following the open Agent Skills format.

| Skill | Targets | Purpose |
|---|---|---|
| `algorithmic-art` | `both` | Deterministic procedural SVGs and Canvas/HTML sketches |
| `brand-guidelines` | `both` | Peridot and `uncoalesced` palette, typography, and layout rules |
| `canvas-design` | `both` | Grid-aligned posters, diagrams, and printable SVG/PDF layouts |
| `code-review` | `both` | Lean, severity-ranked diff and module review |
| `debug-systematic` | `both` | Reproduce, isolate root cause, add regression test, verify |
| `doc-coauthoring` | `both` | Structured technical specs, ADRs, READMEs, and runbooks |
| `docx` | `both` | Word (`.docx`) creation, inspection, and XML-safe edits |
| `explain-codebase` | `both` | Fast repository mapping with `pmem`, `find`/`grep`, and targeted reads |
| `frontend-design` | `both` | Accessible, responsive UI layouts and design systems |
| `git-commit` | `both` | Conventional commits and safe diff staging |
| `local-delegate` | `cloud` | Offload narrow tasks from cloud orchestrators to `local_model` |
| `mcp-builder` | `both` | Zero-dependency or schema-safe MCP JSON-RPC servers |
| `multi-workspace` | `both` | Coordinate across up to 32 attached workspace directories |
| `obsidian-vault` | `both` | Safe editing for Obsidian vaults, YAML frontmatter, and wikilinks |
| `pdf` | `both` | Local PDF text/table extraction and paginated report generation |
| `pmem-recall` | `both` | Use repo-local `.peridot/memory` (`recall` / `focus`) before reading raw files |
| `pptx` | `both` | Clean `.pptx` slide generation, layout alignment, and charts |
| `refactor-lean` | `both` | Reduce duplication and mixed jobs without breaking public APIs |
| `security-check` | `both` | Path traversal, secret scrubbing, and network boundary audit |
| `skill-creator` | `both` | Author concise, secret-free `SKILL.md` modules for Peridot CLI |
| `test-driven` | `both` | Test-first workflow using `cargo test` and minimal diffs |
| `theme-factory` | `both` | Cohesive terminal and web color palettes with contrast checks |
| `webapp-testing` | `both` | Local browser, DOM, console, and HTTP verification |
| `xlsx` | `both` | Live-formula `.xlsx` spreadsheets with error and format checks |

## Progressive Disclosure & Local Prompt Budgeting

Peridot CLI scans both workspace `skills/` and `~/.prdt/skills/` on startup, filtering by `targets`:
- **Local GPU engines (`llama-server`, `strata-poly`)** see `both` and `local` skills, budgeted to ~`1,500` chars.
- **Cloud providers (`nim`, `anthropic`, `openai`, `gemini`)** see `both` and `cloud` skills, budgeted to ~`6,000` chars.

Full `SKILL.md` instructions are loaded only when the model calls `read` on the matching skill path.

## Installing Community Skills

From inside `peridot` TUI:

```text
/skills install owner/repo
```

Or via `cargo run`:

```sh
peridot skills install owner/repo
```

Installed skills live in `~/.prdt/skills/<name>/SKILL.md` (`%USERPROFILE%\.prdt\skills\` on Windows). They are scanned for invisible Unicode characters and secret-like tokens before installation, and never touch the network unless you run `install`.
