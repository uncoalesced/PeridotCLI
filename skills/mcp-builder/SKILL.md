---
name: mcp-builder
description: Design and implement local Model Context Protocol (MCP) servers over stdio or HTTP.
targets: both
---

# MCP Server Engineering

1. Define narrow, single-purpose tools with clear JSON Schemas, descriptive parameter docs, and bounded output sizes so callers never blow their context budget.
2. Protocol & safety checklist (JSON-RPC 2.0):
   - Over `stdio`, keep `stdout` strictly reserved for valid newline-delimited JSON-RPC messages; write logs only to `stderr` or files.
   - Validate all path, budget, and integer bounds (avoid unsigned underflow or negative-to-unsigned wraparound).
   - Canonicalize paths before filesystem access and keep operations inside allowed workspace roots.
   - Redact secrets and strip control characters before echoing inputs in errors.
3. Test end-to-end by piping `initialize`, `tools/list`, and `tools/call` JSON-RPC requests into the server binary and asserting exact schema conformance.
