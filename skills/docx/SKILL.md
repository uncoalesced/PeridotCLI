---
name: docx
description: Create, inspect, and edit Word (.docx) documents cleanly with reproducible scripts.
targets: both
---

# DOCX Document Workflow

1. Inspect the target `.docx` layout first (styles, headings, tables, page margins, headers/footers) by unpacking OOXML (`word/document.xml`) or reading with a local Python `python-docx` script.
2. When building a new report or memo:
   - Use semantic Word styles (`Heading 1`, `Heading 2`, `Normal`, clean table grid borders) instead of manual line-break spacing.
   - Keep fonts consistent across paragraphs and table cells (avoid mixed font runs inside one paragraph).
   - Set explicit column widths and repeat header rows on multi-page tables.
3. Preserve existing comments, tracked changes, or templates when editing an existing `.docx` unless asked to flatten them.
4. Validate output after writing: re-open the generated `.docx`, check paragraph counts, verify no broken XML relationships, and convert/inspect page breaks if LibreOffice or Word is available locally.
