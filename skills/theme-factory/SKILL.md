---
name: theme-factory
description: Generate cohesive terminal and UI color themes with verified WCAG contrast ratios.
targets: both
---

# Theme & Palette Factory

1. Start from semantic color slots: primary background, elevated surface, border hairline, primary text, muted text, primary accent, secondary accent, warning, and error.
2. Contrast & legibility checks:
   - Verify normal body text achieves `>= 4.5:1` luminance contrast against its background and muted captions remain legible (`>= 3:1`).
   - Provide clean ANSI escape or CSS custom-property mappings plus a zero-escape plain fallback for `NO_COLOR`.
   - Test across both dark (`#0D1117`) and light terminal/web surfaces without neon color bleeding.
3. Save generated theme tokens in a single cohesive module so terminal, docs, and web views stay synchronized.
