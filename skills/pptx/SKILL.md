---
name: pptx
description: Build and refine PowerPoint (.pptx) presentations with clear hierarchy and charts.
targets: both
---

# Presentation (.pptx) Workflow

1. Agree on slide count and core thesis per slide before writing slide XML or `python-pptx` generation code.
2. Enforced slide discipline:
   - Keep text concise (`<= 5` short lines per bullet zone, minimum `14 pt` body text).
   - Maintain a consistent palette (3 core colors plus neutrals) and explicit contrast checks (`>= 4.5:1`).
   - Prefer native tables, diagrams, or quantitative charts over dense prose paragraphs.
   - Align every shape to a strict grid (`0.5 in` outer margin, consistent title baseline across slides).
3. When editing an existing deck, inspect slide masters and layouts first so added slides match the deck's existing theme, fonts, and aspect ratio (`16:9` or `4:3`).
4. Verify after generation by opening the saved `.pptx`, checking shape bounding-box overlaps and text overflow, and rendering slides to PNG if LibreOffice is present locally.
