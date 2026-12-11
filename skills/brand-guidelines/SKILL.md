---
name: brand-guidelines
description: Apply Peridot and uncoalesced palette, typography, and visual styling standards.
targets: both
---

# Peridot & uncoalesced Brand Guidelines

Use these styling tokens when generating dashboards, documentation pages, release graphics, slides, or UI components for Peridot and `uncoalesced`.

## Brand Identity

- Always write `uncoalesced` in lowercase across titles, prose, code headers, and captions.
- Keep technical copy concrete: cite exact sizes, timings, memory numbers, and file paths rather than hype adjectives.

## Color Palette

| Role | Hex | Usage |
|---|---|---|
| Abyss Slate (Primary Background) | `#0D1117` | Main dark surface, code canvases, terminal docks |
| Surface Slate | `#161B22` | Cards, panels, status bars, code fences |
| Border Muted | `#30363D` | Dividers, thin table rules, subtle frames |
| Peridot Emerald (Accent) | `#3FB950` | Primary actions, active prompts, gem core highlight |
| Bright Lime | `#7EE787` | Success badges, key status tags |
| Warm Amber | `#D29922` | Warnings, gating prompts, attention indicators |
| Ink Primary | `#E6EDF3` | Body text and headings on dark surfaces |
| Ink Muted | `#8B949E` | Footnotes, timestamps, disclaimers, secondary hints |

## Typography & Layout

- **UI & Headings:** Inter, JetBrains Sans, or clean system sans-serif with tight heading tracking.
- **Code & CLI Output:** JetBrains Mono, Cascadia Code, or Consolas (`tabular-nums`).
- **Grid & Density:** Generous padding, single-pixel hairline borders (`1px solid #30363D`), minimal drop shadows, and high contrast (`>= 4.5:1`).
