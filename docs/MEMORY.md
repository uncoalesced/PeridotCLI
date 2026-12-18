# Peridot Memory (`pmem`) Technical Specification

## 1. Overview

`pmem` (`crates/pmem`) is a pure Rust, zero-dependency executable project memory system (`kind=data` only, prohibiting agent-authored script execution). It provides native `recall`/`memory_write` tooling and is exposed via the Peridot CLI (`peridot memory`, alias `peridot mem`) alongside `crates/pmem-mcp` for Model Context Protocol integration.

## 2. Storage Layout

All project-local memory artifacts reside under `<repo>/.peridot/memory/`, which is excluded via `.gitignore`:
- `ledger.txt`: Immutable append-only record of memory transactions and state mutations (includes `verified_commit` provenance).
- `history.jsonl`: Append-only provenance history log recording fact certainty, commits, and mutation lineage.
- `modules/<id>.pmd`: Markdown-formatted persistent memory module.
- `modules/<id>.deps`: Dependency hash manifest for freshness validation.
- `modules/<id>.history/`: Historical snapshots of modified memory modules.
- `facts.jsonl`: Line-delimited JSON store of extracted factual assertions with `certainty` (`observed`, `inferred`, `user_stated`) and `verified_commit`.
- `index/graph.json`: Structural dependency and relationship graph.
- `index/files.cache`: Cached file modification timestamps and hashes.
- `index/bm25.json`: Inverted index structures for lexical BM25 retrieval.
- `index/vectors.bin`: Binary serialized dense embedding vectors.
- `sessions.mark`: Session boundary and marker tracking.
- Global registry: Shared `<data_dir>/projects.txt` tracking known project paths.

## 3. Three-Tier Recall Pyramid

- **Tier 0 (Router):** Invoked via `peridot memory`, occupying approximately 400 tokens for structural navigation and index summary.
- **Tier 1 (`focus`/`query`):** Multi-signal Reciprocal Rank Fusion (RRF) combining Personalized PageRank, BM25 lexical scoring, and optional loopback embedding generation (`127.0.0.1` `/embedding`). Enforces bounded occupancy (`<=25%` ceiling for `parent:*` or untrusted entries), a small-memory bypass threshold (`<=6000` tokens), and strict strict-budget controls (`--budget`).
- **Tier 2 (`trace <id>` & `why <id>`):** Deep historical graph traversal, `history.jsonl` lineage, certainty metadata, commit provenance, and source inspection for a specific memory identifier.

## 4. Freshness and Admission

- **Dependency Validation:** SHA-256 hashed `.deps` verification yielding states: `FRESH`, `STALE(n)`, `MISSING(n)`, and `UNVERIFIED`.
- **Voyager-Style Admission:** `memory_write` self-test routines enforcing `file:line` and `<session>@eN` resolution, symbol coverage checks, and automatic supersede history maintenance.
- **Security:** Strict exclusion of secret files and sensitive material via `tools::is_secret_file`.

## 5. CLI Subcommands, Configuration, and MCP Tools

- **Subcommands:** `init`, `index`, `recall`, `focus`, `query`, `trace`, `why`, `history`, `conflicts`, `audit`, `record`, `ingest`, `build`, `live`, `status`, `verify`, `export`, `import`.
- **Configuration Flags (`[memory]` section):** `enabled`, `default_budget`, `small_bypass_tokens`, `embed_url`, `embed_model`.
- **MCP Integration:** Exposes `peridot_memory_*` tools for client interaction.
