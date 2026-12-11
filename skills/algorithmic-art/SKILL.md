---
name: algorithmic-art
description: Build deterministic generative visuals, procedural SVGs, and interactive HTML/JS sketches.
targets: both
---

# Algorithmic Visuals & Generative Art

1. Establish the mathematical rule system (seeded PRNG, flow fields, L-systems, noise octaves, or cellular rules) before rendering shapes so outputs are reproducible from an explicit seed.
2. Technical rules:
   - Keep animation timing deterministic when frame-stepping or exporting, and honor `prefers-reduced-motion` for live canvases.
   - Output clean standalone HTML/Canvas, WebGL, or vectorized SVG with explicit `viewBox` dimensions and crisp color palettes.
   - Expose clear parameter constants (seed, density, step size, palette) near the top of the file for rapid iteration.
3. Validate exported SVGs/HTML visually or structurally (zero NaN coordinates, bounded memory, smooth frame times).
