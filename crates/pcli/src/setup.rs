// Engineered by uncoalesced
//! Hermes-style onboarding wizard, arrow-key terminal selector, `doctor`, `config`, and GitHub skill installer.
//! Zero telemetry: never phones home or shares usage/config data.

use crate::{engine, home, theme};
use pmem::format::term_safe;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy)]
struct SetupColors {
    reset: &'static str,
    lime: &'static str,
    grape: &'static str,
    mint: &'static str,
    taupe: &'static str,
    gold: &'static str,
    err: &'static str,
}

impl SetupColors {
    fn active() -> Self {
        if theme::color_disabled() {
            Self {
                reset: "",
                lime: "",
                grape: "",
                mint: "",
                taupe: "",
                gold: "",
                err: "",
            }
        } else {
            Self {
                reset: "\x1b[0m",
                lime: "\x1b[38;2;0;255;25m",
                grape: "\x1b[38;2;140;135;201m",
                mint: "\x1b[38;2;239;249;240m",
                taupe: "\x1b[38;2;161;130;118m",
                gold: "\x1b[38;2;241;196;95m",
                err: "\x1b[38;2;239;45;86m",
            }
        }
    }
}

#[derive(Clone)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub note: String,
}

impl Choice {
    pub fn new(id: &str, label: &str, note: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            note: note.into(),
        }
    }
}

pub fn known_provider_ids() -> &'static [&'static str] {
    &["llama-server", "strata-poly", "nim", "anthropic", "openai", "gemini"]
}

pub fn default_env_var_for_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "nim" => Some("NVIDIA_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        "openai" => Some("OPENAI_API_KEY"),
        "gemini" => Some("GEMINI_API_KEY"),
        _ => None,
    }
}

pub fn env_var_is_set(var_name: &str) -> bool {
    std::env::var(var_name)
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
}

pub fn provider_choices(active: &str) -> Vec<Choice> {
    let tag = |id: &str, base: &str| {
        if id == active {
            format!("{base}  <- currently active")
        } else {
            base.to_string()
        }
    };
    vec![
        Choice::new("llama-server", "llama-server (Local GPU)", &tag("llama-server", "GGUF inference in local VRAM via 127.0.0.1")),
        Choice::new("nim", "NVIDIA NIM", &tag("nim", "Nemotron / Mistral / open models via integrate.api.nvidia.com")),
        Choice::new("anthropic", "Anthropic", &tag("anthropic", "Claude models via Anthropic Messages API")),
        Choice::new("openai", "OpenAI", &tag("openai", "GPT models via OpenAI Chat Completions")),
        Choice::new("gemini", "Google Gemini", &tag("gemini", "Gemini models via Google AI Studio")),
        Choice::new("strata-poly", "strata-poly (Local MoE)", &tag("strata-poly", "Oversize Mixture-of-Experts local loopback engine")),
    ]
}

pub fn model_choices(kind: &str, active_model: Option<&str>, workspace_root: &Path) -> Vec<Choice> {
    let mut out = Vec::new();
    let tag = |id: &str, desc: &str| -> String {
        if active_model == Some(id) {
            format!("{desc}  <- currently in use")
        } else {
            desc.to_string()
        }
    };
    match kind {
        "nim" => {
            for (id, desc) in [
                ("nvidia/nemotron-3.5-lightning-30b-a3b", "Fast 30B-A3B Nemotron agentic model (default)"),
                ("nvidia/nemotron-3.5-super-vl-120b-a12b", "120B-A12B multimodal Nemotron Super"),
                ("nvidia/nemotron-3-ultra-550b-a55b", "550B-A55B flagship reasoning/coding"),
                ("mistralai/mistral-large-4-1t-a52b", "Mistral Large 4 on NIM"),
                ("nvidia/nemotron-3.5-bolt-e4b", "Ultra-fast compact NIM model"),
            ] {
                out.push(Choice::new(id, id, &tag(id, desc)));
            }
        }
        "anthropic" => {
            out.push(Choice::new("claude-opus-5-5", "claude-opus-5-5", &tag("claude-opus-5-5", "Default Claude Opus model")));
        }
        "openai" => {
            out.push(Choice::new("gpt-6.2-astra", "gpt-6.2-astra", &tag("gpt-6.2-astra", "Default OpenAI model")));
        }
        "gemini" => {
            out.push(Choice::new("gemini-4-hydrogen", "gemini-4-hydrogen", &tag("gemini-4-hydrogen", "Default Gemini coding/agentic model")));
        }
        _ => {
            let cfg = crate::load_config();
            if let Some(p) = engine::resolve_model_path(&cfg, workspace_root) {
                let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("local.gguf");
                out.push(Choice::new(fname, fname, &tag(fname, "Detected local GGUF model")));
            }
            out.push(Choice::new("local", "local (auto-detect GGUF)", &tag("local", "Use detected model in models/ or [engine] model")));
        }
    }
    out.push(Choice::new("__custom__", "Enter custom model name", "Type any model ID manually"));
    out.push(Choice::new("__skip__", "Skip (keep current)", "Leave model unchanged"));
    out
}

#[cfg(windows)]
mod win_tty {
    use super::*;

    const STD_INPUT_HANDLE: i32 = -10;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const KEY_EVENT: u16 = 0x0001;
    const VK_RETURN: u16 = 0x0D;
    const VK_ESCAPE: u16 = 0x1B;
    const VK_SPACE: u16 = 0x20;
    const VK_UP: u16 = 0x26;
    const VK_DOWN: u16 = 0x28;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyEventRecord {
        b_key_down: i32,
        w_repeat_count: u16,
        w_virtual_key_code: u16,
        w_virtual_scan_code: u16,
        u_char: u16,
        dw_control_key_state: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputRecord {
        event_type: u16,
        _pad: u16,
        event: [u8; 16],
    }

    extern "system" {
        fn GetStdHandle(n_std_handle: i32) -> isize;
        fn GetConsoleMode(h_console_handle: isize, lp_mode: *mut u32) -> i32;
        fn SetConsoleMode(h_console_handle: isize, dw_mode: u32) -> i32;
        fn ReadConsoleInputW(
            h_console_input: isize,
            lp_buffer: *mut InputRecord,
            n_length: u32,
            lp_number_of_events_read: *mut u32,
        ) -> i32;
    }

    pub fn is_stdin_tty() -> bool {
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            if h == 0 || h == -1 {
                return false;
            }
            let mut mode = 0u32;
            GetConsoleMode(h, &mut mode) != 0
        }
    }

    pub enum KeyAction {
        Up,
        Down,
        Select,
        Toggle,
        Cancel,
    }

    pub fn read_key() -> Option<KeyAction> {
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut rec = InputRecord {
                event_type: 0,
                _pad: 0,
                event: [0; 16],
            };
            let mut read = 0u32;
            loop {
                if ReadConsoleInputW(h, &mut rec, 1, &mut read) == 0 || read == 0 {
                    return None;
                }
                if rec.event_type != KEY_EVENT {
                    continue;
                }
                let ke: KeyEventRecord = std::ptr::read_unaligned(rec.event.as_ptr() as *const KeyEventRecord);
                if ke.b_key_down == 0 {
                    continue;
                }
                match ke.w_virtual_key_code {
                    VK_UP => return Some(KeyAction::Up),
                    VK_DOWN => return Some(KeyAction::Down),
                    VK_RETURN => return Some(KeyAction::Select),
                    VK_SPACE => return Some(KeyAction::Toggle),
                    VK_ESCAPE => return Some(KeyAction::Cancel),
                    _ => {
                        if ke.u_char == b'k' as u16 {
                            return Some(KeyAction::Up);
                        }
                        if ke.u_char == b'j' as u16 {
                            return Some(KeyAction::Down);
                        }
                    }
                }
            }
        }
    }

    pub fn read_secret_line() -> io::Result<String> {
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut orig = 0u32;
            let has_mode = GetConsoleMode(h, &mut orig) != 0;
            if has_mode {
                let _ = SetConsoleMode(h, orig & !ENABLE_ECHO_INPUT);
            }
            let mut buf = String::new();
            let res = io::stdin().read_line(&mut buf);
            if has_mode {
                let _ = SetConsoleMode(h, orig);
            }
            println!();
            res.map(|_| buf.trim().to_string())
        }
    }
}

#[cfg(not(windows))]
mod win_tty {
    use super::*;
    use crate::term_unix::{self, UnixKey};
    pub fn is_stdin_tty() -> bool {
        term_unix::is_stdin_tty()
    }
    pub enum KeyAction { Up, Down, Select, Toggle, Cancel }
    pub fn read_key() -> Option<KeyAction> {
        let _guard = term_unix::RawModeGuard::enter()?;
        loop {
            match term_unix::read_key_raw()? {
                UnixKey::Up | UnixKey::Char('k') => return Some(KeyAction::Up),
                UnixKey::Down | UnixKey::Char('j') => return Some(KeyAction::Down),
                UnixKey::Enter => return Some(KeyAction::Select),
                UnixKey::Char(' ') => return Some(KeyAction::Toggle),
                UnixKey::Esc | UnixKey::CtrlC => return Some(KeyAction::Cancel),
                _ => {}
            }
        }
    }
    pub fn read_secret_line() -> io::Result<String> {
        term_unix::read_secret_line()
    }
}

fn render_choices(choices: &[Choice], selected: usize, c_pal: SetupColors) {
    for (idx, c) in choices.iter().enumerate() {
        print!("\x1b[2K");
        if idx == selected {
            let note = if c.note.is_empty() { String::new() } else { format!(" - {}", c.note) };
            println!("{} -> (●) {}{}{}", c_pal.lime, c.label, note, c_pal.reset);
        } else {
            let note = if c.note.is_empty() {
                String::new()
            } else {
                format!(" {}({}){}", c_pal.taupe, c.note, c_pal.reset)
            };
            println!("    {}(○) {}{}{}", c_pal.mint, c.label, c_pal.reset, note);
        }
    }
    let _ = io::stdout().flush();
}

/// Interactive arrow-key selector on TTY; numbered fallback when piped.
pub fn is_stdin_tty() -> bool {
    win_tty::is_stdin_tty()
}

pub fn prompt_workspace_trust(workspace: &Path) -> bool {
    let c_pal = SetupColors::active();
    println!();
    println!("{}Accessing workspace:{}", c_pal.gold, c_pal.reset);
    println!("{}", tools::show(workspace));
    println!(
        "\n{}Quick safety check: Is this a project you created or one you trust?{}",
        c_pal.mint, c_pal.reset
    );
    println!(
        "{}Peridot CLI will be able to read, edit, and execute files here.{}",
        c_pal.taupe, c_pal.reset
    );
    let choices = vec![
        Choice::new("trust", "Yes, I trust this folder", "remember this workspace as trusted"),
        Choice::new("exit", "No, exit", "leave without reading project files or running tools"),
    ];
    matches!(pick_one("Do you trust the contents of this project?", &choices, 1), Some(0))
}

pub fn pick_one(title: &str, choices: &[Choice], default_idx: usize) -> Option<usize> {
    if choices.is_empty() {
        return None;
    }
    let c_pal = SetupColors::active();
    let mut selected = default_idx.min(choices.len() - 1);
    println!("\n{}{}{}", c_pal.gold, title, c_pal.reset);

    if win_tty::is_stdin_tty() {
        println!("{}   ↑↓ navigate   ENTER/SPACE select   ESC cancel{}", c_pal.taupe, c_pal.reset);
        render_choices(choices, selected, c_pal);
        loop {
            match win_tty::read_key() {
                Some(win_tty::KeyAction::Up) => {
                    selected = if selected == 0 { choices.len() - 1 } else { selected - 1 };
                }
                Some(win_tty::KeyAction::Down) => {
                    selected = (selected + 1) % choices.len();
                }
                Some(win_tty::KeyAction::Select) | Some(win_tty::KeyAction::Toggle) => return Some(selected),
                Some(win_tty::KeyAction::Cancel) | None => return None,
            }
            print!("\x1b[{}A", choices.len());
            render_choices(choices, selected, c_pal);
        }
    } else {
        for (idx, c) in choices.iter().enumerate() {
            let marker = if idx == selected { "*" } else { " " };
            println!("  [{}]{} {} ({})", idx + 1, marker, c.label, c.note);
        }
        print!("{}Select [1-{} or Enter for {}]: {}", c_pal.grape, choices.len(), selected + 1, c_pal.reset);
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).ok().unwrap_or(0) == 0 {
            return Some(selected);
        }
        let t = line.trim();
        if t.is_empty() {
            return Some(selected);
        }
        if t.eq_ignore_ascii_case("q") || t.eq_ignore_ascii_case("esc") {
            return None;
        }
        if let Ok(n) = t.parse::<usize>() {
            if (1..=choices.len()).contains(&n) {
                return Some(n - 1);
            }
        }
        Some(selected)
    }
}

fn render_multi_choices(choices: &[Choice], cursor: usize, checked: &[bool], c_pal: SetupColors) {
    for (idx, c) in choices.iter().enumerate() {
        print!("\x1b[2K");
        let box_mark = if checked[idx] { "[x]" } else { "[ ]" };
        if idx == cursor {
            let note = if c.note.is_empty() { String::new() } else { format!(" - {}", c.note) };
            println!("{} -> {box_mark} {}{}{}", c_pal.lime, c.label, note, c_pal.reset);
        } else {
            let note = if c.note.is_empty() {
                String::new()
            } else {
                format!(" {}({}){}", c_pal.taupe, c.note, c_pal.reset)
            };
            println!("    {}{box_mark} {}{}{}", c_pal.mint, c.label, c_pal.reset, note);
        }
    }
    let _ = io::stdout().flush();
}

/// Keyboard-only checkbox multi-selector (`Up/Down` navigate, `Space` toggle, `Enter` confirm, `Esc` cancel).
pub fn pick_many(title: &str, choices: &[Choice], defaults: &[bool]) -> Option<Vec<usize>> {
    if choices.is_empty() {
        return Some(Vec::new());
    }
    let c_pal = SetupColors::active();
    let mut checked: Vec<bool> = (0..choices.len())
        .map(|i| defaults.get(i).copied().unwrap_or(false))
        .collect();
    let mut cursor = 0usize;
    println!("\n{}{}{}", c_pal.gold, title, c_pal.reset);

    if win_tty::is_stdin_tty() {
        println!("{}   ↑↓ navigate   SPACE toggle   ENTER confirm   ESC cancel{}", c_pal.taupe, c_pal.reset);
        render_multi_choices(choices, cursor, &checked, c_pal);
        loop {
            match win_tty::read_key() {
                Some(win_tty::KeyAction::Up) => {
                    cursor = if cursor == 0 { choices.len() - 1 } else { cursor - 1 };
                }
                Some(win_tty::KeyAction::Down) => {
                    cursor = (cursor + 1) % choices.len();
                }
                Some(win_tty::KeyAction::Toggle) => {
                    checked[cursor] = !checked[cursor];
                }
                Some(win_tty::KeyAction::Select) => {
                    return Some(
                        checked
                            .iter()
                            .enumerate()
                            .filter_map(|(i, &on)| on.then_some(i))
                            .collect(),
                    );
                }
                Some(win_tty::KeyAction::Cancel) | None => return None,
            }
            print!("\x1b[{}A", choices.len());
            render_multi_choices(choices, cursor, &checked, c_pal);
        }
    } else {
        for (idx, c) in choices.iter().enumerate() {
            let mark = if checked[idx] { "x" } else { " " };
            println!("  [{}][{mark}] {} ({})", idx + 1, c.label, c.note);
        }
        print!("{}Comma-separated numbers (Enter keeps defaults): {}", c_pal.grape, c_pal.reset);
        let _ = io::stdout().flush();
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        let t = line.trim();
        if t.eq_ignore_ascii_case("q") || t.eq_ignore_ascii_case("esc") {
            return None;
        }
        if !t.is_empty() {
            checked.fill(false);
            for part in t.split(',') {
                if let Ok(n) = part.trim().parse::<usize>() {
                    if (1..=choices.len()).contains(&n) {
                        checked[n - 1] = true;
                    }
                }
            }
        }
        Some(
            checked
                .iter()
                .enumerate()
                .filter_map(|(i, &on)| on.then_some(i))
                .collect(),
        )
    }
}

/// Interactive preference-focused onboarding (`peridot onboarding` / `/onboarding`).
/// Distinct from `peridot setup` (which handles hardware scan, dirs, trust, diffusion opt-out, models, plugins).
pub fn run_onboarding(workspace_root: &Path) -> Result<(), String> {
    let c = SetupColors::active();
    let _ = home::ensure_layout();
    let mut cfg = crate::load_config();
    println!();
    println!("{}┌── PERIDOT ONBOARDING (Keyboard-Only) ─────────────────────┐{}", c.taupe, c.reset);
    println!("{}│{} Preferences, 12-role profile, API keys, Agent Wire,       {}│{}", c.taupe, c.reset, c.taupe, c.reset);
    println!("{}│{} per-repo skills/plugins, theme, and contextual tips.      {}│{}", c.taupe, c.reset, c.taupe, c.reset);
    println!("{}└───────────────────────────────────────────────────────────┘{}", c.taupe, c.reset);

    // 1. Expanded 12-role profile
    let prof_choices = [
        Choice::new("yes", "Configure my profile (12 roles)", "Sets USER.md so answers match your discipline & style"),
        Choice::new("skip", "Skip profile for now", "Run `peridot setup profile` anytime later"),
    ];
    if pick_one("[01/06] About You", &prof_choices, 0)
        .is_some_and(|i| prof_choices[i].id == "yes")
    {
        write_user_profile(&home::user_profile_path())?;
    }

    // 2. Local / Cloud / Hybrid + hidden API key check
    let mode_choices = [
        Choice::new("hybrid", "Hybrid (Local GPU + Cloud APIs)", "Bidirectional local <-> cloud orchestration"),
        Choice::new("local", "Local Only (Offline)", "Zero bytes leave this machine; forces cloud & wire off"),
        Choice::new("cloud", "Cloud First", "Primary cloud model with optional local offload"),
    ];
    let mode_idx = pick_one("[02/06] Execution Mode (local / cloud / hybrid)", &mode_choices, 0).unwrap_or(0);
    match mode_choices[mode_idx].id.as_str() {
        "local" => {
            cfg.insert("cloud.enabled".into(), "false".into());
            cfg.insert("wire.enabled".into(), "false".into());
            cfg.insert("defaults.provider".into(), "llama-server".into());
        }
        "cloud" | "hybrid" => {
            cfg.insert("cloud.enabled".into(), "true".into());
            let cur_p = cfg.get("defaults.provider").map(String::as_str).unwrap_or("nim");
            let cur_m = cfg.get("defaults.model").map(String::as_str);
            if let Some((p, m)) = pick_provider_and_model(cur_p, cur_m, workspace_root)? {
                cfg.insert("defaults.provider".into(), p);
                if let Some(model) = m {
                    cfg.insert("defaults.model".into(), model);
                }
            }
        }
        _ => {}
    }

    // 3. Optional Agent Wire live internet selection
    let cloud_on = cfg.get("cloud.enabled").map(|v| v != "false").unwrap_or(true);
    if cloud_on {
        let wire_choices = [
            Choice::new("off", "Off (default)", "No live web/Reddit/HN/arXiv access until you toggle /wire on"),
            Choice::new("native", "Native wire_* tools (recommended)", "Zero-dep Rust std + curl search/feed/read/cite/run"),
            Choice::new("both", "Full (native wire_* + agent-wire MCP)", "Also exposes optional external agent-wire MCP bridge"),
        ];
        if let Some(wi) = pick_one("[03/06] Optional Agent Wire (live web, Reddit, HN, GitHub, arXiv)", &wire_choices, 0) {
            match wire_choices[wi].id.as_str() {
                "native" => {
                    cfg.insert("wire.enabled".into(), "true".into());
                    cfg.insert("wire.mode".into(), "native".into());
                }
                "both" => {
                    cfg.insert("wire.enabled".into(), "true".into());
                    cfg.insert("wire.mode".into(), "both".into());
                }
                _ => {
                    cfg.insert("wire.enabled".into(), "false".into());
                }
            }
        }
    } else {
        println!("\n{}[03/06] Agent Wire skipped (offline mode keeps all internet tools off).{}", c.taupe, c.reset);
    }

    // 4. Keyboard-only per-repo skill & plugin checklist
    let ws_key = tools::show(workspace_root);
    let skill_items = [
        Choice::new("ponytail", "Code discipline (Ponytail ultra)", "Minimalist diffs, reuse checks, zero bloat"),
        Choice::new("wire", "Agent Wire skill", "Web/Reddit/HN/arXiv sourcing + UNTRUSTED_DATA envelope"),
        Choice::new("media", "Media & motion graphics (sd-server / OVH / cinetic)", "Image/video generation & verification"),
        Choice::new("discernment", "Discernment check", "Verify factual claims & citations before finishing"),
        Choice::new("plugins", "Local plugins (~/.prdt/plugins/)", "Load enabled local plugin manifests for this repo"),
    ];
    let defs = [true, cfg.get("wire.enabled").is_some_and(|v| v == "true"), true, true, false];
    if let Some(picks) = pick_many(&format!("[04/06] Select skills/plugins for {ws_key}"), &skill_items, &defs) {
        let selected_ids: Vec<&str> = picks.iter().map(|&i| skill_items[i].id.as_str()).collect();
        cfg.insert("onboarding.repo_skills".into(), selected_ids.join(";"));
        if selected_ids.contains(&"plugins") {
            cfg.insert("plugins.enabled".into(), "true".into());
        }
    }

    // 5. Theme picker (incl. Sandy Shores light mode & +custom)
    let cur_theme = cfg.get("ui.theme").map(String::as_str).unwrap_or("peridot");
    let themes = theme_choices(cur_theme);
    let def_ti = themes.iter().position(|t| t.id == cur_theme).unwrap_or(0);
    if let Some(ti) = pick_one("[05/06] Terminal Theme (incl. Sandy Shores light mode & +custom)", &themes, def_ti) {
        let picked = &themes[ti].id;
        if picked == "+custom" {
            if let Ok((ct, _, path)) = theme::prompt_custom_theme() {
                cfg.insert("ui.theme".into(), ct.name);
                println!("{}[saved theme]{} {}", c.lime, c.reset, tools::show(&path));
            }
        } else {
            cfg.insert("ui.theme".into(), picked.clone());
        }
    }

    // 6. Tips prompt (default ON)
    let tip_choices = [
        Choice::new("on", "Keep contextual tips ON (recommended for new users)", "Short keyboard hints with opt-out footer"),
        Choice::new("off", "Turn tips OFF", "You can re-enable anytime with /tip on"),
    ];
    if let Some(ti) = pick_one("[06/06] Contextual Tips", &tip_choices, 0) {
        let on = tip_choices[ti].id == "on";
        crate::tips::set_tips_enabled(&mut cfg, on);
    }

    let saved = home::write_config(&cfg)?;
    println!("\n{}[onboarding complete]{} saved {}", c.lime, c.reset, tools::show(&saved));
    println!("{}Run `peridot setup` for hardware scan, folder trust, diffusion opt-out, and model downloads.{}", c.taupe, c.reset);
    println!("{}{}{}", c.taupe, crate::tips::OPT_OUT_FOOTER, c.reset);
    Ok(())
}

fn read_line_prompt(prompt: &str) -> Result<String, String> {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut buf = String::new();
    io::stdin().read_line(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf.trim().to_string())
}

/// Persist an API key into User Environment (Windows) and current process env, never touching disk files or command lines.
pub fn save_user_env_var(var_name: &str, value: &str) -> Result<(), String> {
    if !llm::valid_env_key(var_name) {
        return Err(format!("invalid env var name '{var_name}'"));
    }
    let val = value.trim();
    if val.is_empty() {
        return Err("API key is empty".into());
    }
    std::env::set_var(var_name, val);
    #[cfg(windows)]
    {
        let mut child = Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "[Environment]::SetEnvironmentVariable($env:PCLI_SET_VAR, [Console]::In.ReadToEnd().Trim(), 'User')",
            ])
            .env("PCLI_SET_VAR", var_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("powershell failed: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(val.as_bytes());
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr);
            return Err(format!("failed to persist User env var {var_name}: {}", msg.trim()));
        }
    }
    Ok(())
}

/// Validate a GitHub repo reference (`owner/repo` or `https://github.com/owner/repo[.git]`).
pub fn normalize_github_repo_url(input: &str) -> Result<(String, String), String> {
    let trimmed = input.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_whitespace() || "\"'`;&|<>()[]{}$".contains(c))
        || trimmed.contains("..")
    {
        return Err("invalid GitHub repository reference".into());
    }
    let path_part = if let Some(rest) = trimmed.strip_prefix("https://github.com/") {
        rest
    } else if trimmed.contains("://") {
        return Err("only https://github.com/owner/repo URLs or owner/repo shorthand are allowed".into());
    } else {
        trimmed
    };
    let clean = path_part.trim_end_matches('/').trim_end_matches(".git");
    let parts: Vec<&str> = clean.split('/').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err("expected owner/repo or https://github.com/owner/repo".into());
    }
    let valid_seg = |s: &str| {
        s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && s != "."
            && s != ".."
    };
    if !valid_seg(parts[0]) || !valid_seg(parts[1]) {
        return Err("repository owner/name contains invalid characters".into());
    }
    let url = format!("https://github.com/{}/{}.git", parts[0], parts[1]);
    Ok((url, parts[1].to_string()))
}

fn collect_skill_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        if ft.is_file() && name == "SKILL.md" {
            out.push(p);
        } else if ft.is_dir() && depth > 0 {
            collect_skill_files(&p, depth - 1, out);
        }
    }
}

/// Shallow-clone a GitHub repository into `<prdt_home>/tmp` and copy any `SKILL.md` folders into `skills_dir`.
pub fn install_skills_from_github(input: &str, skills_dir: &Path) -> Result<Vec<String>, String> {
    let (url, repo_name) = normalize_github_repo_url(input)?;
    let tmp_root = home::tmp_dir();
    fs::create_dir_all(&tmp_root).map_err(|e| format!("{}: {e}", tools::show(&tmp_root)))?;
    fs::create_dir_all(skills_dir).map_err(|e| format!("{}: {e}", tools::show(skills_dir)))?;

    let clone_dir = tmp_root.join(format!("skill-import-{}", std::process::id()));
    if clone_dir.exists() {
        let _ = fs::remove_dir_all(&clone_dir);
    }

    let out = Command::new("git")
        .args(["clone", "--depth", "1", &url])
        .arg(&clone_dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !out.status.success() {
        let _ = fs::remove_dir_all(&clone_dir);
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git clone failed: {}", term_safe(err.trim())));
    }

    let mut found = Vec::new();
    collect_skill_files(&clone_dir, 3, &mut found);
    found.sort();

    let mut installed = Vec::new();
    for skill_md in found {
        let raw_name = if skill_md.parent() == Some(clone_dir.as_path()) {
            repo_name.clone()
        } else {
            skill_md
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or(&repo_name)
                .to_string()
        };
        let folder_name = raw_name.to_ascii_lowercase();
        if !agent::learning::valid_skill_name(&folder_name) {
            continue;
        }
        let Ok(raw_skill) = fs::read_to_string(&skill_md) else {
            continue;
        };
        let clean_skill = agent::learning::strip_invisible_unicode(&raw_skill);
        if agent::learning::contains_secret_shape(&clean_skill) {
            let _ = fs::remove_dir_all(&clone_dir);
            return Err(format!("refusing to install skill '{folder_name}': contains secret-like token material"));
        }
        let dest_dir = skills_dir.join(&folder_name);
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        tools::write_atomic(&dest_dir.join("SKILL.md"), clean_skill.as_bytes()).map_err(|e| e.to_string())?;
        installed.push(folder_name);
    }
    let _ = fs::remove_dir_all(&clone_dir);

    if installed.is_empty() {
        return Err(format!("no SKILL.md files found in {url}"));
    }
    Ok(installed)
}

pub fn ensure_provider_api_key(kind: &str, interactive: bool) -> Result<(), String> {
    let c = SetupColors::active();
    let Some(var) = default_env_var_for_kind(kind) else {
        return Ok(());
    };
    let present = env_var_is_set(var) || (kind == "nim" && env_var_is_set("NIM_API_KEY"));
    if present {
        println!("{}[key]{} {} already set in environment", c.lime, c.reset, var);
        return Ok(());
    }
    if !interactive {
        return Ok(());
    }
    print!("{}Enter {} (input hidden; press Enter to skip): {}", c.grape, var, c.reset);
    let _ = io::stdout().flush();
    let val = win_tty::read_secret_line().map_err(|e| e.to_string())?;
    if val.is_empty() {
        println!("{}[warn]{} skipped {}; set it later before calling {}", c.taupe, c.reset, var, kind);
        return Ok(());
    }
    save_user_env_var(var, &val)?;
    #[cfg(windows)]
    println!("{}[saved]{} {} saved to User environment (never written to config files)", c.lime, c.reset, var);
    #[cfg(not(windows))]
    {
        let rc = if cfg!(target_os = "macos") {
            "~/.zshrc"
        } else if std::env::var_os("TERMUX_VERSION").is_some() {
            "~/.bashrc or $PREFIX/etc/bash.bashrc"
        } else {
            "~/.bashrc"
        };
        println!(
            "{}[active]{} {} set for this session (never written to disk). Persist in {rc} with:\n  export {var}=\"<your-key>\"",
            c.lime, c.reset, var
        );
    }
    Ok(())
}

/// Interactive provider + model selector used by both `peridot setup model` and TUI `/model`.
pub fn pick_provider_and_model(
    current_provider: &str,
    current_model: Option<&str>,
    workspace_root: &Path,
) -> Result<Option<(String, Option<String>)>, String> {
    let c = SetupColors::active();
    let p_choices = provider_choices(current_provider);
    let def_p = p_choices.iter().position(|ch| ch.id == current_provider).unwrap_or(0);
    let Some(p_idx) = pick_one("Select provider:", &p_choices, def_p) else {
        return Ok(None);
    };
    let chosen_provider = p_choices[p_idx].id.clone();

    let m_choices = model_choices(&chosen_provider, current_model, workspace_root);
    let def_m = current_model
        .and_then(|m| m_choices.iter().position(|ch| ch.id == m))
        .unwrap_or(0);
    let chosen_model = match pick_one(&format!("Select default model for {chosen_provider}:"), &m_choices, def_m) {
        Some(idx) => match m_choices[idx].id.as_str() {
            "__skip__" => current_model.map(str::to_string),
            "__custom__" => {
                let custom = read_line_prompt(&format!("{}Custom model id: {}", c.grape, c.reset))?;
                if custom.is_empty() { current_model.map(str::to_string) } else { Some(custom) }
            }
            id => Some(id.to_string()),
        },
        None => current_model.map(str::to_string),
    };

    ensure_provider_api_key(&chosen_provider, true)?;
    Ok(Some((chosen_provider, chosen_model)))
}

pub fn occupation_choices() -> Vec<Choice> {
    vec![
        Choice::new("software_engineer", "Software Engineer / Developer", "Code, debugging, tests, and architecture"),
        Choice::new("ai_ml_engineer", "AI / ML Engineer", "Model training, inference pipelines, and evals"),
        Choice::new("data_analyst", "Data Scientist / Data Analyst", "SQL, data cleaning, notebooks, and BI"),
        Choice::new("product_manager", "Product Manager", "Specs, roadmaps, synthesis, and PRDs"),
        Choice::new("devops_architect", "DevOps / Cloud & Systems Architect", "Infra, CI/CD, containers, and reliability"),
        Choice::new("content_marketer", "Content Creator / Copywriter / Marketer", "Drafts, campaigns, docs, and positioning"),
        Choice::new("designer", "UI/UX & Graphic Designer", "Design systems, layouts, and visual prototypes"),
        Choice::new("financial_analyst", "Financial Analyst / Accountant", "Modeling, audits, spreadsheets, and reporting"),
        Choice::new("legal_researcher", "Legal Associate / Researcher", "Contracts, case research, and structured review"),
        Choice::new("support_ops", "Customer Support & Operations Specialist", "Triage, playbooks, and workflow automation"),
        Choice::new("student", "Student", "Coursework, projects, and learning"),
        Choice::new("other", "Other", "Type your own role"),
    ]
}

pub fn theme_choices(active: &str) -> Vec<Choice> {
    let mut list: Vec<Choice> = theme::ThemeKind::all()
        .iter()
        .map(|t| {
            let tag = if t.name() == active { "  <- active" } else { "" };
            Choice::new(
                t.name(),
                &format!("{}  {}", t.name(), t.swatch()),
                &format!("{}{tag}", t.description()),
            )
        })
        .collect();
    for custom in theme::list_custom_themes() {
        let tag = if custom == active { "  <- active" } else { "" };
        list.push(Choice::new(
            &custom,
            &format!("{custom}  [custom]"),
            &format!("Saved custom 5-hex theme{tag}"),
        ));
    }
    list.push(Choice::new(
        "+custom",
        "+ custom",
        "Create a new 5-hex custom theme saved to ~/.prdt/themes/",
    ));
    list
}

fn write_user_profile(path: &Path) -> Result<(), String> {
    let c = SetupColors::active();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let name = read_line_prompt(&format!("\n{}Name: What should Peridot address you as? {}", c.grape, c.reset))?;
    let who = if name.is_empty() { "Developer" } else { name.as_str() };

    let roles = occupation_choices();
    let role = match pick_one("What best describes what you do?", &roles, 0) {
        Some(idx) if roles[idx].id == "other" => {
            let custom = read_line_prompt(&format!("{}Tell Peridot what you do: {}", c.grape, c.reset))?;
            if custom.is_empty() {
                "Other".to_string()
            } else {
                custom
            }
        }
        Some(idx) => roles[idx].label.clone(),
        None => "Software Engineer / Developer".to_string(),
    };

    let content = format!("# User Profile\n\n- Name: {who}\n- Role: {role}\n");
    tools::write_atomic(path, content.as_bytes())?;
    println!("{}[saved]{} Personal profile updated for {who} ({role})", c.lime, c.reset);
    Ok(())
}

fn copy_bundled_skills_if_present(workspace_root: &Path, dest_skills: &Path) {
    let src = workspace_root.join("skills");
    if !src.is_dir() {
        return;
    }
    if let Ok(rd) = fs::read_dir(&src) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() && p.join("SKILL.md").is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    let target = dest_skills.join(name);
                    if !target.exists() && fs::create_dir_all(&target).is_ok() {
                        let _ = fs::copy(p.join("SKILL.md"), target.join("SKILL.md"));
                    }
                }
            }
        }
    }
}

pub fn run_wizard(section: Option<&str>, workspace_root: &Path) -> Result<(), String> {
    let c = SetupColors::active();
    let prdt = home::ensure_layout()?;
    let mut cfg = crate::load_config();
    copy_bundled_skills_if_present(workspace_root, &home::skills_dir());

    match section {
        Some("model") => {
            let cur_p = cfg.get("defaults.provider").map(String::as_str).unwrap_or("llama-server");
            let cur_m = cfg.get("defaults.model").map(String::as_str);
            if let Some((p, m)) = pick_provider_and_model(cur_p, cur_m, workspace_root)? {
                cfg.insert("defaults.provider".into(), p.clone());
                if let Some(model) = m {
                    cfg.insert("defaults.model".into(), model);
                } else {
                    cfg.remove("defaults.model");
                }
                if llm::CLOUD_KINDS.contains(&p.as_str()) {
                    cfg.insert("cloud.enabled".into(), "true".into());
                }
                let saved_to = home::write_config(&cfg)?;
                println!("{}[saved]{} {}", c.lime, c.reset, tools::show(&saved_to));
            }
            return Ok(());
        }
        Some("skills") => {
            let repo = read_line_prompt(&format!(
                "{}Paste GitHub skill repo (owner/repo or https://github.com/owner/repo, Enter to skip): {}",
                c.grape, c.reset
            ))?;
            if !repo.is_empty() {
                let installed = install_skills_from_github(&repo, &home::skills_dir())?;
                println!("{}[installed skills]{} {}", c.lime, c.reset, installed.join(", "));
            }
            return Ok(());
        }
        Some("profile") => {
            return write_user_profile(&home::user_profile_path());
        }
        Some(other) => {
            return Err(format!("unknown setup section '{other}' (use: model, skills, profile)"));
        }
        None => {}
    }

    let m = theme::mosaic_lines(0, theme::ThemeKind::Uncoalesced.active_palette());
    println!();
    println!("{}┌── PERIDOT SOVEREIGN KERNEL SETUP ─────────────────────────┐{}", c.taupe, c.reset);
    println!("{}│{} {}PERIDOT CLI v{}{} · Zero-Telemetry Local & Hybrid Setup   {} {}│{}", c.taupe, c.reset, c.lime, env!("CARGO_PKG_VERSION"), c.reset, m[0], c.taupe, c.reset);
    println!("{}│{} Home: {:<48} {} {}│{}", c.taupe, c.reset, tools::show(&prdt), m[1], c.taupe, c.reset);
    println!("{}│{} {:<54} {} {}│{}", c.taupe, c.reset, "Keys stay in env vars only — never written to disk", m[2], c.taupe, c.reset);
    println!("{}└───────────────────────────────────────────────────────────┘{}", c.taupe, c.reset);

    let mode_choices = [
        Choice::new("hybrid", "Hybrid (NVIDIA NIM / Cloud + Local GPU offload)", "Orchestrate via NIM/cloud and offload subtasks to VRAM"),
        Choice::new("local", "Local GPU Only", "Auto-load GGUF into VRAM via 127.0.0.1 llama-server"),
        Choice::new("full", "Full Walkthrough", "Configure engine, model, skills, personal profile, and theme"),
        Choice::new("blank", "Minimal Offline", "Local-only defaults, zero external keys"),
    ];
    let Some(flow_idx) = pick_one("[01/05] How should Peridot run on this machine?", &mode_choices, 0) else {
        println!("{}Setup cancelled.{}", c.taupe, c.reset);
        return Ok(());
    };
    let flow = mode_choices[flow_idx].id.as_str();

    if flow == "blank" {
        cfg.insert("cloud.enabled".into(), "false".into());
        cfg.insert("defaults.provider".into(), "llama-server".into());
        cfg.insert("defaults.mode".into(), "workspace-write".into());
        cfg.insert("ui.theme".into(), "peridot".into());
    } else if flow == "local" {
        cfg.insert("cloud.enabled".into(), "false".into());
        cfg.insert("defaults.provider".into(), "llama-server".into());
        if let Some(p) = engine::resolve_model_path(&cfg, workspace_root) {
            cfg.insert("engine.model".into(), tools::show(&p));
        }
    } else {
        println!("\n{}[02/05] Model & Credentials{}", c.gold, c.reset);
        let cur_p = cfg.get("defaults.provider").map(String::as_str).unwrap_or("nim");
        let cur_m = cfg.get("defaults.model").map(String::as_str);
        if let Some((p, m)) = pick_provider_and_model(cur_p, cur_m, workspace_root)? {
            cfg.insert("defaults.provider".into(), p.clone());
            if let Some(model) = m {
                cfg.insert("defaults.model".into(), model);
            }
            if llm::CLOUD_KINDS.contains(&p.as_str()) {
                cfg.insert("cloud.enabled".into(), "true".into());
            }
        }
    }

    if flow == "full" || flow == "hybrid" {
        println!("\n{}[03/05] Skills (SKILL.md){}", c.gold, c.reset);
        let repo = read_line_prompt(&format!(
            "{}Install skills from GitHub? (owner/repo or https://github.com/..., Enter to skip): {}",
            c.grape, c.reset
        ))?;
        if !repo.is_empty() {
            match install_skills_from_github(&repo, &home::skills_dir()) {
                Ok(names) => println!("{}[installed]{} {}", c.lime, c.reset, names.join(", ")),
                Err(e) => println!("{}[warn]{} {e}", c.err, c.reset),
            }
        }
    }

    // Hardware profile scan -> ~/.prdt/hardware.json
    let hw = crate::hardware::detect_hardware();
    let hw_saved = crate::hardware::save_hardware_profile(&hw);
    println!(
        "\n{}[hardware]{} tier={} ram={}GB vram={}GB gpu={} ({})",
        c.lime,
        c.reset,
        hw.tier.as_str(),
        hw.total_ram_gb,
        hw.total_vram_gb,
        hw.gpus.len(),
        hw_saved.as_ref().map(|p| tools::show(p)).unwrap_or_else(|_| "not saved".into())
    );
    println!("  Recommended models: `peridot models recommend` or `peridot models search --uncensored <query>`");

    // Folder trust explanation
    println!("\n{}[folder trust]{} Peridot only reads AGENTS.md, hooks, and project configs from trusted folders.", c.gold, c.reset);
    println!("  Trust list: {} (edit or approve on launch for each workspace).", tools::show(&home::trusted_workspaces_path()));

    // Diffusion opt-out prompt (DEFAULT ON)
    let diff_choices = [
        Choice::new("on", "Keep local diffusion ON (default)", "Enables sd-server / sd-cli / OpenVideoHarness image & video tools"),
        Choice::new("off", "Turn diffusion OFF", "Sets [media] allow_diffusion = false"),
    ];
    if let Some(di) = pick_one("Local image/video diffusion (sd-server) is ON by default. Keep enabled or turn off?", &diff_choices, 0) {
        let on = diff_choices[di].id == "on";
        cfg.insert("media.allow_diffusion".into(), if on { "true" } else { "false" }.into());
    }

    // Tips prompt (DEFAULT ON)
    let tip_choices = [
        Choice::new("on", "Leave contextual tips enabled (default)", "Short command tips while learning Peridot"),
        Choice::new("off", "Turn tips off", "Re-enable anytime via /tip on"),
    ];
    if let Some(ti) = pick_one("Do you want to leave contextual tips enabled?", &tip_choices, 0) {
        crate::tips::set_tips_enabled(&mut cfg, tip_choices[ti].id == "on");
    }

    if flow == "full" {
        println!("\n{}[04/05] About You{}", c.gold, c.reset);
        let prof_choices = [
            Choice::new("yes", "Yes - personalize my profile", "Set how Peridot addresses you and your role"),
            Choice::new("skip", "Skip for now", "Run 'peridot setup profile' anytime later"),
        ];
        if pick_one("Personalize Peridot? (Tailors responses to your name and role)", &prof_choices, 0)
            .is_some_and(|i| prof_choices[i].id == "yes")
        {
            write_user_profile(&home::user_profile_path())?;
        }

        println!("\n{}[05/05] Terminal Theme{}", c.gold, c.reset);
        let cur_theme = cfg.get("ui.theme").map(String::as_str).unwrap_or("peridot");
        let themes = theme_choices(cur_theme);
        if let Some(ti) = pick_one("Choose your terminal palette:", &themes, 0) {
            let picked = &themes[ti].id;
            if picked == "+custom" {
                if let Ok((ct, _, path)) = theme::prompt_custom_theme() {
                    cfg.insert("ui.theme".into(), ct.name);
                    println!("{}[saved theme]{} {}", c.lime, c.reset, tools::show(&path));
                }
            } else {
                cfg.insert("ui.theme".into(), picked.clone());
            }
        }
    }

    cfg.entry("agent.agents_md".into()).or_insert_with(|| "true".into());
    cfg.entry("agent.skills".into()).or_insert_with(|| "true".into());
    cfg.entry("sessions.enabled".into()).or_insert_with(|| "true".into());
    cfg.entry("memory.enabled".into()).or_insert_with(|| "true".into());
    cfg.entry("learning.write_approval".into()).or_insert_with(|| "true".into());

    let saved = home::write_config(&cfg)?;

    println!("\n{}────────────────────────────────────────────────────────────{}", c.taupe, c.reset);
    println!("{}To edit your configuration:{}", c.mint, c.reset);
    println!("  {}peridot onboarding{}      Personalize roles, keys, Agent Wire, repo skills, theme & tips", c.lime, c.reset);
    println!("  {}peridot setup{}           Hardware scan, dirs, folder trust, diffusion opt-out & models", c.lime, c.reset);
    println!("  {}peridot setup model{}     Change provider / model / API key", c.lime, c.reset);
    println!("  {}peridot setup skills{}    Install skills from a GitHub repo", c.lime, c.reset);
    println!("  {}peridot setup profile{}   Edit ~/.prdt/USER.md", c.lime, c.reset);
    println!("  {}peridot config{}          View current settings", c.lime, c.reset);
    println!("\n{}Config file:{} {}", c.taupe, c.reset, tools::show(&saved));
    println!("{}Ready to go! Run `peridot` (or `prdt`) to start, or `peridot doctor` to check health.{}", c.lime, c.reset);
    println!("{}{}{}", c.taupe, crate::tips::OPT_OUT_FOOTER, c.reset);
    Ok(())
}

pub fn run_config() -> Result<(), String> {
    let path = home::read_config_path();
    let cfg = crate::load_config();
    println!("home: {}", tools::show(&home::prdt_home()));
    println!("config: {}", tools::show(&path));
    if cfg.is_empty() {
        println!("(no config file yet; run `peridot setup`)");
    } else {
        for (k, v) in cfg {
            println!("{k} = {v}");
        }
    }
    Ok(())
}

pub fn run_doctor(workspace_root: &Path) -> Result<(), String> {
    let c = SetupColors::active();
    let prdt = home::prdt_home();
    let cfg = crate::load_config();
    let cfg_path = home::read_config_path();
    let bin = engine::resolve_llama_bin(&cfg);
    let model = engine::resolve_model_path(&cfg, workspace_root);
    let git_ok = Command::new("git").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let curl_ok = Command::new(curl_bin).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let cloud_on = cfg.get("cloud.enabled").map_or(true, |v| v != "false");

    println!("{}Peridot Doctor{}", c.lime, c.reset);
    println!("  home:       {} (exists={})", tools::show(&prdt), prdt.is_dir());
    println!("  config:     {} (exists={})", tools::show(&cfg_path), cfg_path.is_file());
    println!("  skills dir: {} (exists={})", tools::show(&home::skills_dir()), home::skills_dir().is_dir());
    println!("  plugins dir: {} (exists={})", tools::show(&home::plugins_dir()), home::plugins_dir().is_dir());
    let plugin_disc = crate::plugins::discover(&home::plugins_dir(), &cfg);
    for line in crate::plugins::format_doctor_lines(&plugin_disc) {
        println!("{line}");
    }
    println!("  memory dir: {} (exists={})", tools::show(&home::memory_dir()), home::memory_dir().is_dir());
    println!("  memories:   {} (exists={})", tools::show(&home::memories_dir()), home::memories_dir().is_dir());
    println!("  heart/mind: HEART.md={} MIND.md={}", home::heart_path().is_file(), home::mind_path().is_file());
    println!("  telemetry:  disabled (hardcoded; zero network tracking)");
    println!("  cloud:      {}", if cloud_on { "enabled (explicit cloud requests only)" } else { "disabled (100% on-device)" });
    println!("  a11y:       NO_COLOR={} reduced_motion={}", theme::color_disabled(), theme::reduced_motion(&cfg));
    println!("  llama-bin:  {}", bin.as_ref().map(|p| tools::show(p)).unwrap_or_else(|| "not found".into()));
    println!("  gguf-model: {}", model.as_ref().map(|p| tools::show(p)).unwrap_or_else(|| "not found".into()));
    println!("  git / curl: git={} {}={}", git_ok, curl_bin, curl_ok);
    println!(
        "  api keys:   NVIDIA={} NIM={} ANTHROPIC={} OPENAI={} GEMINI={}",
        env_var_is_set("NVIDIA_API_KEY"),
        env_var_is_set("NIM_API_KEY"),
        env_var_is_set("ANTHROPIC_API_KEY"),
        env_var_is_set("OPENAI_API_KEY"),
        env_var_is_set("GEMINI_API_KEY"),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_skill_url_validation() {
        let (u, r) = normalize_github_repo_url("uncoalesced/peridot-skills").unwrap();
        assert_eq!(u, "https://github.com/uncoalesced/peridot-skills.git");
        assert_eq!(r, "peridot-skills");

        let (u2, _) = normalize_github_repo_url("https://github.com/uncoalesced/peridot-skills.git/").unwrap();
        assert_eq!(u2, "https://github.com/uncoalesced/peridot-skills.git");

        assert!(normalize_github_repo_url("http://github.com/a/b").is_err());
        assert!(normalize_github_repo_url("https://evil.com/a/b").is_err());
        assert!(normalize_github_repo_url("a/b; rm -rf /").is_err());
        assert!(normalize_github_repo_url("../escape/repo").is_err());
    }

    #[test]
    fn occupation_choices_has_12_roles_with_student_and_other() {
        let roles = occupation_choices();
        assert_eq!(roles.len(), 12);
        assert_eq!(roles[10].id, "student");
        assert_eq!(roles[10].label, "Student");
        assert_eq!(roles[11].id, "other");
        assert_eq!(roles[11].label, "Other");
    }
}
