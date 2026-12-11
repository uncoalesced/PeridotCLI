---
name: pdf
description: Extract text/tables from PDFs and generate clean paginated PDF reports locally.
targets: both
---

# PDF Processing & Generation

1. Before parsing or generating a PDF, check which local tools exist (`pdftotext`, `pdfinfo`, `mutool`, `pypdf`, `pdfplumber`, `reportlab`, or `weasyprint`).
2. Extracting content from existing PDFs:
   - Use `pdftotext -layout` or `pdfplumber` for tables and columnar layouts rather than naive character dumps.
   - Verify page count, bounding boxes, and table alignment against sampled pages before acting on extracted numbers.
3. Building PDFs from Markdown/HTML or code:
   - Set explicit page size (`A4` or `Letter`), safe margins (`>= 18 mm`), running headers/footers with page numbers, and `break-inside: avoid` on tables and code blocks.
   - Inspect rendered pages or re-extract text to catch clipped lines, overlapping footers, and orphan headings before finishing.
