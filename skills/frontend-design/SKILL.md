---
name: frontend-design
description: Build clean, responsive web interfaces with intentional typography, palette, and motion.
targets: both
---

# Frontend Interface Design

1. Inspect the project's existing styling stack, components, tokens, and target viewport sizes before authoring new UI.
2. Design principles:
   - Commit to a clear visual direction (palette tokens, typography pairing, spacing scale) using CSS variables at the root.
   - Prioritize visual hierarchy, keyboard focus outlines (`:focus-visible`), `prefers-reduced-motion` support, and mobile responsiveness down to `360px` width.
   - Avoid bloated dependency trees or repetitive card boilerplate when native CSS Grid, Flexbox, and semantic HTML (`header`, `main`, `nav`, `button`) solve the layout cleanly.
3. Verify the finished UI by checking build/type errors, inspecting responsive breakpoints, and testing keyboard navigation and dark/light contrast.
