---
name: local-delegate
description: Offload summarization, extraction, boilerplate, or quick file analysis from a cloud orchestrator (e.g. NVIDIA NIM) to the local GPU model via `local_model`.
targets: cloud
---

# Delegating Work to the Local Model

When running on a cloud orchestrator (`nim`, `anthropic`, `openai`, `gemini`), you have access to the `local_model` tool.

## When to call `local_model`
- Summarizing large files, logs, or module internals you already retrieved.
- Generating repetitive boilerplate, test cases, or first-pass drafts.
- Checking whether a snippet satisfies a checklist before you synthesize the final answer.

## How to call `local_model`
1. Pass a self-contained `prompt` containing the exact text or context the local model needs (it has no tool access of its own).
2. Optionally pass a concise `system` instruction to shape output format (e.g., JSON or bullet points).
3. Verify the local model's response against workspace files before acting on file edits or final claims.
