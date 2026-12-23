# Accessibility Statement

Peridot CLI is built for keyboard-only terminal workflows across Windows, Linux, macOS, and Android Termux. This document records the accessibility controls verified in our codebase alongside honest current limitations.

## Supported Accessibility Features

### Color and Contrast

- **`NO_COLOR` and `TERM=dumb`:** Setting `NO_COLOR=1` (any non-empty value, per [no-color.org](https://no-color.org/)) or `TERM=dumb` disables ANSI color escapes across the interactive TUI, onboarding wizard (`peridot setup`), arrow-key pickers, `peridot doctor`, and `[approve]` prompts.
- **Non-color status indicators:** Prompts, warnings, errors, and selections always include text markers (`[ready]`, `[warn]`, `[error]`, `[approve]`, `-> (●)`, `(○)`, `[1]*`) so status never depends on color alone.
- **Five built-in themes:** Switch persistent palettes via `/theme` (`peridot`, `uncoalesced`, `obsidian`, `amber`, `phosphor`), including high-contrast dark-background options (`obsidian`, `phosphor`, `amber`).

### Reduced Motion and Calm Output

- **Opt-out of banner animation:** Set `PERIDOT_NO_BLINK=1`, `REDUCE_MOTION=1`, or add `[ui] reduced_motion = true` (or `blink = false`) in `config.toml` to disable the 1,000 ms cursor blink inside the banner gem and eliminate idle wakeups (`INFINITE` / blocking `poll(-1)`).
- **Calm prompt line:** The `peridot>` input line never runs timers, spinners, or flashing dividers around your cursor while typing.
- **Control-character sanitization:** `pmem::format::term_safe` neutralizes raw terminal escape sequences from model errors and memory text before printing.

### Keyboard-Only and Non-TTY Workflows

- **Zero mouse dependency:** All navigation, `/` command popup filtering (`Up`/`Down`/`Tab`/`Enter`/`Esc`), `Ctrl+A`/`C`/`X`/`V`/`W`/`U`/`K`/`L` editing, and onboarding pickers (`Up`/`Down`/`j`/`k`/`Enter`/`Space`/`Esc`) run strictly from the keyboard.
- **Screen-reader-friendly and scripted modes:** Every picker falls back automatically to numbered choices on piped stdin, and `peridot exec` / `peridot exec --json` provide single-turn plain text or structured JSONL output without raw TUI redraws.
- **Diagnostics:** Run `peridot doctor` to inspect active settings (`a11y: NO_COLOR=... reduced_motion=...`).

## Known Limitations

- **Live screen-reader testing is incomplete:** We have not yet run end-to-end interactive sessions under NVDA, JAWS, VoiceOver, or Orca. Until verified, we recommend setting `NO_COLOR=1` and `PERIDOT_NO_BLINK=1` (or using `peridot exec`) to minimize ANSI escape noise in speech output.
- **No `--no-banner` flag yet:** The 7-row wordmark and gem print once on interactive startup. Terminals narrower than 76 columns get a one-line banner instead; there is no flag to force it.
- **Minimalist POSIX Termios targets:** Raw-mode line editing targets standard Linux architectures (`x86_64`, `aarch64`, `arm`, `x86`, `riscv64`), macOS, and Android Termux; less common BSD/Unix targets fall back cleanly to line-buffered stdin.
- **Prompt horizontal scrolling:** Very long prompts that wrap past a single terminal row in the interactive editor can misalign cursor column math until horizontal viewport scrolling is added.

## Contributor Checklist

When modifying `crates/pcli`:

1. Route all colors through `ThemeKind::active_palette()` or `SetupColors::active()` (verify zero `\x1b` escapes when `NO_COLOR=1`).
2. Guard all blinking or timed redraws behind `theme::reduced_motion(&cfg)`.
3. Verify piped stdin behavior still works cleanly without a TTY.

## Reporting Accessibility Barriers

If any terminal behavior blocks assistive technology, low-vision readability, or keyboard navigation, please open an issue labeled `accessibility` on GitHub or email `mail@uncoalesced.com` with your OS, terminal emulator, and assistive software version.
