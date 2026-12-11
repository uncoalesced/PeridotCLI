---
name: xlsx
description: Read, analyze, and generate Excel (.xlsx) workbooks with live formulas and audit checks.
targets: both
---

# Spreadsheet (.xlsx) Workflow

1. Inspect existing sheets, named ranges, formulas, and number formats before modifying any workbook (`openpyxl` with `data_only=False` for formulas, `data_only=True` for cached values).
2. Workbook engineering rules:
   - Put dynamic Excel formulas (`SUM`, `XLOOKUP`, `INDEX/MATCH`, `SUMIFS`) in computed cells rather than hardcoding totals.
   - Separate inputs/assumptions visually (for example, distinct input font color) from formula outputs.
   - Format currencies, percentages, dates, and column widths explicitly so no `###` truncation appears.
   - Guard against `#REF!`, `#DIV/0!`, `#VALUE!`, `#NAME?`, and circular references.
3. Always keep backup or versioned outputs when editing sensitive financial workbooks, and verify calculated results with LibreOffice recalc or formula trace assertions before reporting done.
