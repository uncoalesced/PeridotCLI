// Engineered by uncoalesced
//! Interactive terminal UI: Peridot CLI gem banner (blinking cursor), bottom-docked or inline prompt,
//! upward/inline live `/`, `/model`, `/effort`, `/permissions`, `/access` popups, Shift+Tab permission cycling,
//! full Ctrl+ editing/clipboard, persistent themes, and multi-workspace support.

use crate::paste::{self, PasteStore};
use crate::theme::{self, Palette, ThemeKind, GEM_CORE_COL_OFFSET, GEM_CORE_ROW_OFFSET};
use crate::{engine, home, setup, TuiOpts};
use llm::Message;
use pmem::format::term_safe;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

pub struct SlashCmd {
    pub name: &'static str,
    pub desc: &'static str,
}

pub const SLASH_COMMANDS: &[SlashCmd] = &[
    SlashCmd { name: "/help", desc: "Show all interactive commands" },
    SlashCmd { name: "/model", desc: "Switch provider/model or manage favorites (/model local, /model fav p:m)" },
    SlashCmd { name: "/effort", desc: "Set model thinking & effort (/effort fast|low|medium|high|max)" },
    SlashCmd { name: "/permissions", desc: "Set workflow permissions (plan | manual | accept-edits | auto)" },
    SlashCmd { name: "/access", desc: "Set local shell/file access (strict | auto | full)" },
    SlashCmd { name: "/setup", desc: "Hardware scan, .prdt dirs, folder trust, diffusion opt-out, models, plugins" },
    SlashCmd { name: "/onboarding", desc: "Keyboard-only personalization: 12 roles, keys, Agent Wire, repo skills, theme & tips" },
    SlashCmd { name: "/tips", desc: "Toggle or list contextual tips (/tip on|off|enable|disable|list)" },
    SlashCmd { name: "/connect", desc: "Connect a model provider & API key" },
    SlashCmd { name: "/provider", desc: "Switch provider (llama-server, strata-poly, nim, anthropic, openai, gemini)" },
    SlashCmd { name: "/workspace", desc: "Manage attached workspace folders (list | add <dir> | remove <dir>)" },
    SlashCmd { name: "/theme", desc: "Switch theme (peridot, uncoalesced, obsidian, amber, phosphor, sandy-shores, custom)" },
    SlashCmd { name: "/wire", desc: "Toggle or check native Agent Wire live internet access (/wire [on|off|status])" },
    SlashCmd { name: "/skills", desc: "List, install, pin, or unarchive skills (/skills install|pin|unarchive)" },
    SlashCmd { name: "/learn", desc: "Distill this workflow or topic into a reusable skill (/learn [topic])" },
    SlashCmd { name: "/reflect", desc: "Save durable session learnings into pmem, MIND.md, or skills" },
    SlashCmd { name: "/evolve", desc: "Promote clustered MIND.md instincts into reusable skills" },
    SlashCmd { name: "/memory", desc: "Run pmem recall or focus (/memory <path|symbol>)" },
    SlashCmd { name: "/init", desc: "Initialize .peridot/memory, AGENTS.md, and USER.md" },
    SlashCmd { name: "/review", desc: "Review uncommitted git changes" },
    SlashCmd { name: "/ponytail", desc: "Set coding discipline level or checklist (/ponytail [off|lite|full|ultra|review|audit])" },
    SlashCmd { name: "/debt", desc: "Scan workspace for `shortcut:` / `ponytail:` debt markers" },
    SlashCmd { name: "/projects", desc: "List or prune registered projects (/projects [list|prune])" },
    SlashCmd { name: "/doctor", desc: "Verify .prdt home, local engine, API keys, and zero telemetry" },
    SlashCmd { name: "/btw", desc: "Ask a one-shot side question without adding to session" },
    SlashCmd { name: "/new", desc: "Start a fresh session and clear history" },
    SlashCmd { name: "/undo", desc: "Remove the last user/assistant exchange (--changes also restores latest checkpoint)" },
    SlashCmd { name: "/checkpoints", desc: "List recorded file checkpoints in this session" },
    SlashCmd { name: "/restore", desc: "Restore files from a checkpoint (/restore <cp-id|last> [path] [--force])" },
    SlashCmd { name: "/diff", desc: "Show file diff for a checkpoint (/diff [cp-id])" },
    SlashCmd { name: "/compact", desc: "Summarize older turns to free context" },
    SlashCmd { name: "/context", desc: "Inspect prompt sections, budget, pruning, and compaction (/context [budget|explain <sec>])" },
    SlashCmd { name: "/fork", desc: "Branch current conversation into a new session" },
    SlashCmd { name: "/export", desc: "Export session messages as JSON or self-contained HTML (--html [file])" },
    SlashCmd { name: "/reload", desc: "Reload config, AGENTS.md, USER.md, and skills" },
    SlashCmd { name: "/sessions", desc: "List saved sessions" },
    SlashCmd { name: "/mode", desc: "Legacy alias for permission policy (read-only | workspace-write | yolo)" },
    SlashCmd { name: "/clear", desc: "Clear conversation history (alias for /new)" },
    SlashCmd { name: "/exit", desc: "Exit Peridot CLI (or type 'exit')" },
];

const DISCLAIMER_TEXT: &str = "Peridot is AI and can make mistakes, be sure to double check its outputs.";

pub fn is_exit_command(input: &str) -> bool {
    let t = input.trim();
    t.eq_ignore_ascii_case("exit")
        || t.eq_ignore_ascii_case("quit")
        || t.eq_ignore_ascii_case("/exit")
        || t.eq_ignore_ascii_case("/quit")
}

/// Filter slash commands for the live popup: prefix matches first, then substring matches.
pub fn filter_commands(input: &str) -> Vec<&'static SlashCmd> {
    let q = input.trim().to_ascii_lowercase();
    if !q.starts_with('/') {
        return Vec::new();
    }
    let mut prefix_hits = Vec::new();
    let mut sub_hits = Vec::new();
    for cmd in SLASH_COMMANDS {
        if cmd.name.starts_with(&q) {
            prefix_hits.push(cmd);
        } else if cmd.name.contains(q.trim_start_matches('/'))
            || cmd.desc.to_ascii_lowercase().contains(q.trim_start_matches('/'))
        {
            sub_hits.push(cmd);
        }
    }
    prefix_hits.extend(sub_hits);
    prefix_hits
}

/// Pure-Rust prompt line editor supporting cursor movement, `Ctrl+A` select-all, and word edits.
#[derive(Debug, Clone, Default)]
pub struct LineEditor {
    pub buf: Vec<char>,
    pub cursor: usize,
    pub selected_all: bool,
    undo_stack: Vec<(Vec<char>, usize)>,
    redo_stack: Vec<(Vec<char>, usize)>,
}

impl LineEditor {
    pub fn snapshot_undo(&mut self) {
        if self.undo_stack.len() >= 64 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push((self.buf.clone(), self.cursor));
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        if let Some((prev_buf, prev_cur)) = self.undo_stack.pop() {
            self.redo_stack.push((self.buf.clone(), self.cursor));
            self.buf = prev_buf;
            self.cursor = prev_cur.min(self.buf.len());
            self.selected_all = false;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some((next_buf, next_cur)) = self.redo_stack.pop() {
            self.undo_stack.push((self.buf.clone(), self.cursor));
            self.buf = next_buf;
            self.cursor = next_cur.min(self.buf.len());
            self.selected_all = false;
            true
        } else {
            false
        }
    }

    pub fn as_string(&self) -> String {
        self.buf.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn clear(&mut self) {
        self.buf.clear();
        self.cursor = 0;
        self.selected_all = false;
    }

    pub fn set_text(&mut self, s: &str) {
        self.buf = s.chars().collect();
        self.cursor = self.buf.len();
        self.selected_all = false;
    }

    pub fn select_all(&mut self) {
        if !self.buf.is_empty() {
            self.selected_all = true;
            self.cursor = self.buf.len();
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.selected_all {
            self.buf.clear();
            self.cursor = 0;
            self.selected_all = false;
        }
        self.buf.insert(self.cursor, ch);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.selected_all {
            self.buf.clear();
            self.cursor = 0;
            self.selected_all = false;
        }
        for ch in s.chars() {
            let norm = if ch == '\r' || ch == '\n' || ch == '\t' { ' ' } else { ch };
            self.buf.insert(self.cursor, norm);
            self.cursor += 1;
        }
    }

    pub fn backspace(&mut self) -> bool {
        if self.selected_all {
            self.clear();
            return true;
        }
        if self.cursor > 0 {
            self.cursor -= 1;
            self.buf.remove(self.cursor);
            return true;
        }
        false
    }

    pub fn delete(&mut self) -> bool {
        if self.selected_all {
            self.clear();
            return true;
        }
        if self.cursor < self.buf.len() {
            self.buf.remove(self.cursor);
            return true;
        }
        false
    }

    pub fn move_left(&mut self) {
        self.selected_all = false;
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    pub fn move_right(&mut self) {
        self.selected_all = false;
        if self.cursor < self.buf.len() {
            self.cursor += 1;
        }
    }

    pub fn move_home(&mut self) {
        self.selected_all = false;
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.selected_all = false;
        self.cursor = self.buf.len();
    }

    pub fn move_word_left(&mut self) {
        self.selected_all = false;
        while self.cursor > 0 && self.buf[self.cursor - 1].is_whitespace() {
            self.cursor -= 1;
        }
        while self.cursor > 0 && !self.buf[self.cursor - 1].is_whitespace() {
            self.cursor -= 1;
        }
    }

    pub fn move_word_right(&mut self) {
        self.selected_all = false;
        let len = self.buf.len();
        while self.cursor < len && !self.buf[self.cursor].is_whitespace() {
            self.cursor += 1;
        }
        while self.cursor < len && self.buf[self.cursor].is_whitespace() {
            self.cursor += 1;
        }
    }

    pub fn delete_word_back(&mut self) -> bool {
        if self.selected_all {
            self.clear();
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        let old = self.cursor;
        self.move_word_left();
        let start = self.cursor;
        self.buf.drain(start..old);
        true
    }

    pub fn clear_to_start(&mut self) -> bool {
        if self.selected_all {
            self.clear();
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        self.buf.drain(0..self.cursor);
        self.cursor = 0;
        true
    }

    pub fn clear_to_end(&mut self) -> bool {
        if self.selected_all {
            self.clear();
            return true;
        }
        if self.cursor >= self.buf.len() {
            return false;
        }
        self.buf.truncate(self.cursor);
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(windows, allow(dead_code))]
enum InputEvent {
    Char(char),
    Enter,
    Backspace,
    Delete,
    Tab,
    ShiftTab,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    WordLeft,
    WordRight,
    CtrlA,
    CtrlC,
    CtrlD,
    CtrlK,
    CtrlL,
    CtrlU,
    CtrlV,
    CtrlW,
    CtrlX,
    AltV,
    CmdV,
    CmdC,
    CmdX,
    CmdA,
    CmdZ,
    CmdShiftZ,
    PasteStart,
    PasteEnd,
}

#[cfg(windows)]
mod platform_console {
    use super::InputEvent;

    const STD_INPUT_HANDLE: i32 = -10;
    const STD_OUTPUT_HANDLE: i32 = -11;
    const STD_ERROR_HANDLE: i32 = -12;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const LEFT_CTRL_PRESSED: u32 = 0x0008;
    const RIGHT_CTRL_PRESSED: u32 = 0x0004;
    const LEFT_ALT_PRESSED: u32 = 0x0002;
    const RIGHT_ALT_PRESSED: u32 = 0x0001;
    const SHIFT_PRESSED: u32 = 0x0010;
    const VK_V: u16 = 0x56;
    const KEY_EVENT: u16 = 0x0001;
    const VK_BACK: u16 = 0x08;
    const VK_TAB: u16 = 0x09;
    const VK_RETURN: u16 = 0x0D;
    const VK_ESCAPE: u16 = 0x1B;
    const VK_END: u16 = 0x23;
    const VK_HOME: u16 = 0x24;
    const VK_LEFT: u16 = 0x25;
    const VK_UP: u16 = 0x26;
    const VK_RIGHT: u16 = 0x27;
    const VK_DOWN: u16 = 0x28;
    const VK_DELETE: u16 = 0x2E;
    const WAIT_OBJECT_0: u32 = 0;
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Coord {
        pub x: i16,
        pub y: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct SmallRect {
        pub left: i16,
        pub top: i16,
        pub right: i16,
        pub bottom: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct ConsoleScreenBufferInfo {
        pub dw_size: Coord,
        pub dw_cursor_position: Coord,
        pub w_attributes: u16,
        pub sr_window: SmallRect,
        pub dw_maximum_window_size: Coord,
    }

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
        fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        fn GetNumberOfConsoleInputEvents(h_console_input: isize, lpc_number_of_events: *mut u32) -> i32;
        fn ReadConsoleInputW(
            h_console_input: isize,
            lp_buffer: *mut InputRecord,
            n_length: u32,
            lp_number_of_events_read: *mut u32,
        ) -> i32;
        fn GetConsoleScreenBufferInfo(h_console_output: isize, lp_info: *mut ConsoleScreenBufferInfo) -> i32;
        fn ReadConsoleOutputCharacterW(
            h_console_output: isize,
            lp_character: *mut u16,
            n_length: u32,
            dw_read_coord: Coord,
            lp_number_of_chars_read: *mut u32,
        ) -> i32;
        fn WriteConsoleOutputCharacterW(
            h_console_output: isize,
            lp_character: *const u16,
            n_length: u32,
            dw_write_coord: Coord,
            lp_number_of_chars_written: *mut u32,
        ) -> i32;
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> isize;
        fn GlobalLock(h_mem: isize) -> *mut u16;
        fn GlobalUnlock(h_mem: isize) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(h_wnd_new_owner: isize) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(u_format: u32, h_mem: isize) -> isize;
        fn GetClipboardData(u_format: u32) -> isize;
        fn CloseClipboard() -> i32;
    }

    pub struct RawInputGuard {
        handle: isize,
        orig: u32,
    }

    impl RawInputGuard {
        pub fn enter() -> Option<Self> {
            let h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            let mut orig_mode = 0u32;
            if h == 0 || h == -1 || unsafe { GetConsoleMode(h, &mut orig_mode) == 0 } {
                return None;
            }
            let raw_mode = orig_mode & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
            unsafe {
                let _ = SetConsoleMode(h, raw_mode);
            }
            Some(Self { handle: h, orig: orig_mode })
        }

        pub fn wait_or_read(&self, timeout_ms: Option<u32>, out: &mut Vec<InputEvent>) -> bool {
            let wait_ms = timeout_ms.unwrap_or(0xFFFF_FFFF);
            if unsafe { WaitForSingleObject(self.handle, wait_ms) } != WAIT_OBJECT_0 {
                return false;
            }
            let mut avail = 0u32;
            unsafe {
                let _ = GetNumberOfConsoleInputEvents(self.handle, &mut avail);
            }
            let to_read = avail.clamp(1, 16);
            for _ in 0..to_read {
                let mut rec = InputRecord { event_type: 0, _pad: 0, event: [0; 16] };
                let mut read = 0u32;
                if unsafe { ReadConsoleInputW(self.handle, &mut rec, 1, &mut read) } == 0 || read == 0 {
                    break;
                }
                if rec.event_type != KEY_EVENT {
                    continue;
                }
                let ke: KeyEventRecord = unsafe { std::ptr::read_unaligned(rec.event.as_ptr() as *const KeyEventRecord) };
                if ke.b_key_down == 0 {
                    continue;
                }
                let ctrl = (ke.dw_control_key_state & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED)) != 0;
                let alt = (ke.dw_control_key_state & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED)) != 0;
                let shift = (ke.dw_control_key_state & SHIFT_PRESSED) != 0;
                let ev = if alt && !ctrl && ke.w_virtual_key_code == VK_V {
                    Some(InputEvent::AltV)
                } else {
                    match ke.u_char {
                        1 => Some(InputEvent::CtrlA),
                        3 => Some(InputEvent::CtrlC),
                        4 => Some(InputEvent::CtrlD),
                        11 => Some(InputEvent::CtrlK),
                        12 => Some(InputEvent::CtrlL),
                        21 => Some(InputEvent::CtrlU),
                        22 => Some(InputEvent::CtrlV),
                        23 => Some(InputEvent::CtrlW),
                        24 => Some(InputEvent::CtrlX),
                        26 => Some(if shift { InputEvent::CmdShiftZ } else { InputEvent::CmdZ }),
                        _ => match ke.w_virtual_key_code {
                            VK_LEFT => Some(if ctrl { InputEvent::WordLeft } else { InputEvent::Left }),
                            VK_RIGHT => Some(if ctrl { InputEvent::WordRight } else { InputEvent::Right }),
                            VK_HOME => Some(InputEvent::Home),
                            VK_END => Some(InputEvent::End),
                            VK_DELETE => Some(InputEvent::Delete),
                            VK_UP => Some(InputEvent::Up),
                            VK_DOWN => Some(InputEvent::Down),
                            VK_TAB => Some(if shift { InputEvent::ShiftTab } else { InputEvent::Tab }),
                            VK_ESCAPE => Some(InputEvent::Esc),
                            VK_BACK => Some(InputEvent::Backspace),
                            VK_RETURN => Some(InputEvent::Enter),
                            _ if ke.u_char >= 32 => char::from_u32(ke.u_char as u32).map(InputEvent::Char),
                            _ => None,
                        },
                    }
                };
                if let Some(e) = ev {
                    out.push(e);
                }
            }
            true
        }
    }

    impl Drop for RawInputGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = SetConsoleMode(self.handle, self.orig);
            }
        }
    }

    pub fn enable_vt_mode() {
        for handle_id in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            unsafe {
                let h = GetStdHandle(handle_id);
                if h != 0 && h != -1 {
                    let mut mode: u32 = 0;
                    if GetConsoleMode(h, &mut mode) != 0 {
                        let _ = SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
                    }
                }
            }
        }
    }

    pub fn current_cursor_pos() -> Option<(i16, i16)> {
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            if h == 0 || h == -1 {
                return None;
            }
            let mut info = std::mem::zeroed::<ConsoleScreenBufferInfo>();
            if GetConsoleScreenBufferInfo(h, &mut info) == 0 {
                return None;
            }
            Some((info.dw_cursor_position.x, info.dw_cursor_position.y))
        }
    }

    pub fn terminal_size() -> (u16, u16) {
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            if h == 0 || h == -1 {
                return (80, 24);
            }
            let mut info = std::mem::zeroed::<ConsoleScreenBufferInfo>();
            if GetConsoleScreenBufferInfo(h, &mut info) == 0 {
                return (80, 24);
            }
            let w = (info.sr_window.right - info.sr_window.left + 1).max(20) as u16;
            let h_rows = (info.sr_window.bottom - info.sr_window.top + 1).max(10) as u16;
            (w, h_rows)
        }
    }

    pub fn write_gem_core_char(pos: (i16, i16), cursor_block: bool, p: crate::theme::Palette) {
        unsafe {
            let h = GetStdHandle(STD_OUTPUT_HANDLE);
            if h == 0 || h == -1 {
                return;
            }
            let mut info = std::mem::zeroed::<ConsoleScreenBufferInfo>();
            if GetConsoleScreenBufferInfo(h, &mut info) == 0 {
                return;
            }
            let coord = Coord { x: pos.0, y: pos.1 };
            if coord.y < info.sr_window.top || coord.y > info.sr_window.bottom {
                return;
            }
            let mut existing = 0u16;
            let mut read = 0u32;
            if ReadConsoleOutputCharacterW(h, &mut existing, 1, coord, &mut read) == 0 || read != 1 {
                return;
            }
            if existing != ('_' as u16) && existing != ('█' as u16) {
                return;
            }
            let ch = crate::theme::gem_cursor(cursor_block);
            if !p.reset.is_empty() {
                let vp_row = coord.y - info.sr_window.top + 1;
                let vp_col = coord.x - info.sr_window.left + 1;
                if vp_row >= 1 && vp_col >= 1 {
                    print!("\x1b7\x1b[{vp_row};{vp_col}H{}{ch}{}\x1b8", p.accent, p.reset);
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                    return;
                }
            }
            let ch_u16: u16 = ch as u16;
            let mut written = 0u32;
            let _ = WriteConsoleOutputCharacterW(h, &ch_u16, 1, coord, &mut written);
        }
    }

    pub fn set_clipboard_text(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * 2;
        unsafe {
            if OpenClipboard(0) == 0 {
                return false;
            }
            let _ = EmptyClipboard();
            let h_mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if h_mem == 0 {
                let _ = CloseClipboard();
                return false;
            }
            let ptr = GlobalLock(h_mem);
            if ptr.is_null() {
                let _ = CloseClipboard();
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(h_mem);
            let ok = SetClipboardData(CF_UNICODETEXT, h_mem) != 0;
            let _ = CloseClipboard();
            ok
        }
    }

    pub fn get_clipboard_text() -> Option<String> {
        unsafe {
            if OpenClipboard(0) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle == 0 {
                let _ = CloseClipboard();
                return None;
            }
            let ptr = GlobalLock(handle);
            if ptr.is_null() {
                let _ = CloseClipboard();
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 65536 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let out = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(handle);
            let _ = CloseClipboard();
            Some(out)
        }
    }
}

#[cfg(not(windows))]
mod platform_console {
    use super::InputEvent;
    use crate::term_unix::{self, UnixKey};

    pub struct RawInputGuard {
        _inner: term_unix::RawModeGuard,
    }

    impl RawInputGuard {
        pub fn enter() -> Option<Self> {
            if !term_unix::is_stdin_tty() {
                return None;
            }
            let inner = term_unix::RawModeGuard::enter()?;
            term_unix::enable_enhanced_input();
            Some(Self { _inner: inner })
        }

        pub fn wait_or_read(&self, timeout_ms: Option<u32>, out: &mut Vec<InputEvent>) -> bool {
            let to = timeout_ms.map(|m| m as i32);
            if !term_unix::wait_for_input(to) {
                return false;
            }
            if let Some(key) = term_unix::read_key_raw() {
                let ev = match key {
                    UnixKey::Char(c) => InputEvent::Char(c),
                    UnixKey::Enter => InputEvent::Enter,
                    UnixKey::Backspace => InputEvent::Backspace,
                    UnixKey::Delete => InputEvent::Delete,
                    UnixKey::Tab => InputEvent::Tab,
                    UnixKey::ShiftTab => InputEvent::ShiftTab,
                    UnixKey::Esc => InputEvent::Esc,
                    UnixKey::Up => InputEvent::Up,
                    UnixKey::Down => InputEvent::Down,
                    UnixKey::Left => InputEvent::Left,
                    UnixKey::Right => InputEvent::Right,
                    UnixKey::Home => InputEvent::Home,
                    UnixKey::End => InputEvent::End,
                    UnixKey::WordLeft => InputEvent::WordLeft,
                    UnixKey::WordRight => InputEvent::WordRight,
                    UnixKey::CtrlA => InputEvent::CtrlA,
                    UnixKey::CtrlC => InputEvent::CtrlC,
                    UnixKey::CtrlD => InputEvent::CtrlD,
                    UnixKey::CtrlK => InputEvent::CtrlK,
                    UnixKey::CtrlL => InputEvent::CtrlL,
                    UnixKey::CtrlU => InputEvent::CtrlU,
                    UnixKey::CtrlV => InputEvent::CtrlV,
                    UnixKey::CtrlW => InputEvent::CtrlW,
                    UnixKey::CtrlX => InputEvent::CtrlX,
                    UnixKey::AltV => InputEvent::AltV,
                    UnixKey::CmdV => InputEvent::CmdV,
                    UnixKey::CmdC => InputEvent::CmdC,
                    UnixKey::CmdX => InputEvent::CmdX,
                    UnixKey::CmdA => InputEvent::CmdA,
                    UnixKey::CmdZ => InputEvent::CmdZ,
                    UnixKey::CmdShiftZ => InputEvent::CmdShiftZ,
                    UnixKey::PasteStart => InputEvent::PasteStart,
                    UnixKey::PasteEnd => InputEvent::PasteEnd,
                };
                out.push(ev);
            }
            true
        }
    }

    impl Drop for RawInputGuard {
        fn drop(&mut self) {
            term_unix::disable_enhanced_input();
        }
    }

    pub fn enable_vt_mode() {}

    pub fn current_cursor_pos() -> Option<(i16, i16)> {
        term_unix::query_cursor_pos().map(|(r, c)| (c as i16, r as i16))
    }

    pub fn terminal_size() -> (u16, u16) {
        term_unix::terminal_size()
    }

    pub fn write_gem_core_char(pos: (i16, i16), cursor_block: bool, p: crate::theme::Palette) {
        if pos.0 >= 1 && pos.1 >= 1 {
            let color = p.accent.to_string();
            term_unix::write_gem_core_char((pos.1 as u16, pos.0 as u16), cursor_block, &color, p.reset);
        }
    }

    pub fn set_clipboard_text(text: &str) -> bool {
        term_unix::set_clipboard_text(text)
    }

    pub fn get_clipboard_text() -> Option<String> {
        term_unix::get_clipboard_text()
    }
}

/// `PERIDOT` + `CLI` in half-block letters, beside gem rows 1-3.
const WORDMARK: [(&str, &str); 3] = [
    ("█▀▀█ █▀▀▀ █▀▀█ ▀█▀ █▀▀▄ █▀▀█ ▀▀█▀▀", "█▀▀▀ █    ▀█▀"),
    ("█▄▄█ █▀▀▀ █▄▄▀  █  █  █ █  █   █  ", "█    █     █ "),
    ("█    █▄▄▄ █  █ ▄█▄ █▄▄▀ █▄▄█   █  ", "█▄▄▄ █▄▄▄ ▄█▄"),
];

/// Narrower terminals get a one-line banner: a wrapped gem is unreadable.
const BANNER_COLS: u16 = 76;

fn banner_rows(p: Palette) -> [String; 7] {
    let mut rows = theme::peridot_gem_lines(false, p);
    for (row, (name, cli)) in rows[1..4].iter_mut().zip(WORDMARK) {
        // Bold default foreground, not `p.text`: near-white theme text vanishes on a light terminal.
        row.push_str(&format!("   {}{}{name}   {}{cli}{}", p.reset, p.bold, p.accent, p.reset));
    }
    rows[5].push_str(&format!(
        "   {}TERMINAL CODING AGENT v{} · ENGINEERED BY UNCOALESCED{}",
        p.secondary,
        env!("CARGO_PKG_VERSION"),
        p.reset
    ));
    rows
}

fn print_banner(
    p: Palette,
    theme_name: &str,
    provider_name: &str,
    model_display: &str,
    perm: tools::PermissionMode,
    access: tools::AccessLevel,
    effort: &str,
    thinking_on: bool,
    skills_count: usize,
    roots: &[PathBuf],
    status_notice: Option<(bool, &str)>,
    tip: Option<&str>,
    docked: bool,
) -> Option<(i16, i16)> {
    let (width, _) = platform_console::terminal_size();
    let wide = width >= BANNER_COLS;
    println!();
    if wide {
        for line in banner_rows(p) {
            println!("  {line}");
        }
    } else {
        println!("  {}{}>_ {}{}PERIDOT {}CLI{} v{}", p.bold, p.accent, p.reset, p.bold, p.accent, p.reset, env!("CARGO_PKG_VERSION"));
    }

    let primary = roots.first().map(|r| tools::show(r)).unwrap_or_default();
    let ws_suffix = if roots.len() > 1 {
        format!(" (+{} dirs)", roots.len() - 1)
    } else {
        String::new()
    };
    let think_tag = if thinking_on { "thinking" } else { "fast" };
    let mut below = vec![
        String::new(),
        format!(
            "  {}{} · {} ({} / {}) · perm={} · access={} · {}{}",
            p.muted, provider_name, model_display, effort, think_tag, perm.as_str(), access.as_str(), theme_name, p.reset
        ),
        format!(
            "  {}{}{} · {} skills · / commands · shift+tab perm · exit{}",
            p.muted, primary, ws_suffix, skills_count, p.reset
        ),
    ];
    if let Some((is_err, msg)) = status_notice {
        let (color, tag) = if is_err { (p.error, "[warn]") } else { (p.accent, "[ready]") };
        below.push(format!("  {color}{tag}{} {}", p.reset, term_safe(msg)));
    }
    if let Some(tip) = tip {
        below.push(format!("{}{tip}{}", p.muted, p.reset));
    }
    below.push(String::new());
    for line in &below {
        println!("{line}");
    }

    // Push the banner clear of the 4 dock rows now, so nothing scrolls it after the gem is located.
    let reserve = if docked { 4 } else { 0 };
    print!("{}", "\n".repeat(reserve));
    let end = platform_console::current_cursor_pos();
    if docked {
        print!("\x1b[{reserve}A");
    }
    let rows_below: usize = below.iter().map(|l| screen_rows(l, width as usize)).sum();
    let core_to_end = (7 - GEM_CORE_ROW_OFFSET) + (rows_below + reserve) as i16;
    // Win32 cursor columns are 0-based, POSIX reports are 1-based.
    let left = if cfg!(windows) { 2 } else { 3 };
    end.filter(|_| wide)
        .map(|(_, y)| (left + GEM_CORE_COL_OFFSET, y - core_to_end))
        .filter(|&(_, y)| cfg!(windows) || y >= 1)
}

/// Terminal rows `text` takes at `width` columns, ignoring SGR colour codes.
fn screen_rows(text: &str, width: usize) -> usize {
    text.split('\n')
        .map(|line| {
            let mut in_sgr = false;
            let cols = line
                .chars()
                .filter(|&c| {
                    let visible = !in_sgr && c != '\x1b';
                    in_sgr = if in_sgr { c != 'm' } else { c == '\x1b' };
                    visible
                })
                .count();
            cols.div_ceil(width.max(1)).max(1)
        })
        .sum()
}

fn print_tui_help(p: Palette) {
    println!("{}Peridot Interactive Commands:{}", p.accent, p.reset);
    for cmd in SLASH_COMMANDS {
        println!("  {}{:<14}{} {}", p.secondary, cmd.name, p.reset, cmd.desc);
    }
    println!("{}Shortcuts:{} {}", p.muted, p.reset, paste::platform_shortcut_hint());
}

/// Favorites helpers (`model.favorites` = up to 3 semicolon-separated `provider:model` entries).
pub fn parse_favorites(cfg: &BTreeMap<String, String>) -> Vec<String> {
    cfg.get("model.favorites")
        .map(|s| {
            s.split(';')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .take(3)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn add_favorite(cfg: &mut BTreeMap<String, String>, entry: &str) -> Result<Vec<String>, String> {
    let trimmed = entry.trim();
    if trimmed.is_empty() || !trimmed.contains(':') {
        return Err("usage: /model fav <provider:model>".into());
    }
    let mut favs = parse_favorites(cfg);
    favs.retain(|x| !x.eq_ignore_ascii_case(trimmed));
    favs.insert(0, trimmed.to_string());
    favs.truncate(3);
    cfg.insert("model.favorites".into(), favs.join(";"));
    home::write_config(cfg)?;
    Ok(favs)
}

pub fn remove_favorite(cfg: &mut BTreeMap<String, String>, entry: &str) -> Result<Vec<String>, String> {
    let trimmed = entry.trim();
    let mut favs = parse_favorites(cfg);
    favs.retain(|x| !x.eq_ignore_ascii_case(trimmed));
    if favs.is_empty() {
        cfg.remove("model.favorites");
    } else {
        cfg.insert("model.favorites".into(), favs.join(";"));
    }
    home::write_config(cfg)?;
    Ok(favs)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PopupItem {
    label: String,
    desc: String,
    tab_fill: String,
    enter_submit: String,
}

fn ordered_model_root_items(cfg: &BTreeMap<String, String>) -> Vec<PopupItem> {
    let default_prov = cfg
        .get("defaults.provider")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("llama-server");
    let mut out = Vec::new();
    let mut seen_providers = Vec::new();

    let push_prov = |id: &str, desc: &str, seen: &mut Vec<String>, out: &mut Vec<PopupItem>| {
        if seen.iter().any(|s| s == id) {
            return;
        }
        seen.push(id.to_string());
        out.push(PopupItem {
            label: id.to_string(),
            desc: desc.to_string(),
            tab_fill: format!("/model {id} "),
            enter_submit: format!("/model {id}"),
        });
    };

    push_prov(default_prov, "Default provider [active]", &mut seen_providers, &mut out);
    if !engine::is_local_kind(default_prov) {
        push_prov("local", "Local GPU engine (llama-server / GGUF)", &mut seen_providers, &mut out);
    }

    for fav in parse_favorites(cfg).into_iter().take(3) {
        out.push(PopupItem {
            label: format!("* {fav}"),
            desc: "Favorited model".to_string(),
            tab_fill: format!("/model {fav}"),
            enter_submit: format!("/model {fav}"),
        });
    }

    for pid in ["llama-server", "strata-poly", "nim", "anthropic", "openai", "gemini"] {
        let desc = match pid {
            "llama-server" => "Local llama.cpp server (127.0.0.1)",
            "strata-poly" => "Local Strata-Poly server (127.0.0.1)",
            "nim" => "NVIDIA NIM cloud endpoint",
            "anthropic" => "Anthropic Claude API",
            "openai" => "OpenAI API",
            "gemini" => "Google Gemini API",
            _ => "Provider",
        };
        push_prov(pid, desc, &mut seen_providers, &mut out);
    }

    for k in cfg.keys() {
        if let Some(rest) = k.strip_prefix("providers.") {
            if let Some(name) = rest.strip_suffix(".kind") {
                push_prov(name, "Custom provider from config.toml", &mut seen_providers, &mut out);
            }
        }
    }
    out
}

fn fetch_or_cached_models(
    provider_arg: &str,
    cfg: &BTreeMap<String, String>,
    cache: &mut BTreeMap<String, Vec<llm::models::ModelInfo>>,
) -> Vec<llm::models::ModelInfo> {
    let target_prov = if provider_arg.eq_ignore_ascii_case("local") {
        let def = cfg.get("defaults.provider").map(String::as_str).unwrap_or("llama-server");
        if engine::is_local_kind(def) { def } else { "llama-server" }
    } else {
        provider_arg
    };
    if let Some(hit) = cache.get(target_prov) {
        return hit.clone();
    }
    let spec = crate::resolve_provider_spec(cfg, Some(target_prov.to_string()), None, None);
    let cloud_enabled = cfg.get("cloud.enabled").map(|v| v != "false").unwrap_or(true);
    let models = match llm::models::list_models(
        &spec.kind,
        spec.base_url.as_deref(),
        cloud_enabled,
        spec.env_key.as_deref(),
    ) {
        Ok(list) if !list.is_empty() => list,
        _ => llm::models::fallback_models(&spec.kind),
    };
    cache.insert(target_prov.to_string(), models.clone());
    models
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    s.chars().take(max_chars).collect()
}

fn horizontal_window(text: &str, cursor_chars: usize, max_cols: usize) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let max_cols = max_cols.max(1);
    let c = cursor_chars.min(chars.len());
    let win_start = if c >= max_cols { c - max_cols + 1 } else { 0 };
    let win_end = (win_start + max_cols).min(chars.len());
    let slice: String = chars[win_start..win_end].iter().collect();
    (slice, c - win_start)
}

struct ScrollRegionGuard {
    active: bool,
    height: u16,
}

impl ScrollRegionGuard {
    fn enter(bottom_dock: bool, width: u16, height: u16, p: Palette) -> Self {
        let _ = (width, p);
        let mut guard = Self { active: false, height: 0 };
        guard.sync(bottom_dock, height);
        guard
    }

    fn sync(&mut self, want_active: bool, height: u16) {
        let next_active = want_active && height >= 12;
        if self.active == next_active && (!next_active || self.height == height) {
            return;
        }
        if self.active {
            for offset in 0..4u16 {
                let row = self.height.saturating_sub(offset);
                print!("\x1b[{row};1H\x1b[2K");
            }
            print!("\x1b[r");
        }
        if next_active {
            let scroll_bottom = height.saturating_sub(4);
            print!("\x1b[1;{scroll_bottom}r\x1b[{scroll_bottom};1H");
        }
        let _ = io::stdout().flush();
        self.active = next_active;
        self.height = height;
    }
}

impl Drop for ScrollRegionGuard {
    fn drop(&mut self) {
        if self.active {
            let h = self.height;
            for offset in 0..4u16 {
                let row = h.saturating_sub(offset);
                print!("\x1b[{row};1H\x1b[2K");
            }
            print!("\x1b[r\x1b[{h};1H\n");
            let _ = io::stdout().flush();
        }
    }
}

struct DockState<'a> {
    palette: Palette,
    bottom_dock: bool,
    provider_name: &'a str,
    model_label: &'a str,
    effort: &'a str,
    effort_levels: &'a [String],
    thinking_on: bool,
    perm: &'a mut tools::PermissionMode,
    access: &'a tools::AccessLevel,
    cfg: &'a BTreeMap<String, String>,
    model_cache: &'a mut BTreeMap<String, Vec<llm::models::ModelInfo>>,
}

fn build_popup_items(text: &str, dock: &mut DockState<'_>) -> Vec<PopupItem> {
    if !text.starts_with('/') {
        return Vec::new();
    }
    if !text.contains(' ') {
        return filter_commands(text)
            .into_iter()
            .take(6)
            .map(|c| PopupItem {
                label: c.name.to_string(),
                desc: c.desc.to_string(),
                tab_fill: format!("{} ", c.name),
                enter_submit: c.name.to_string(),
            })
            .collect();
    }
    let Some((cmd, rest)) = text.split_once(' ') else {
        return Vec::new();
    };
    match cmd.to_ascii_lowercase().as_str() {
        "/model" => {
            if let Some((prov_tok, model_filter)) = rest.split_once(' ') {
                let prov = prov_tok.trim();
                let mf = model_filter.trim().to_ascii_lowercase();
                let models = fetch_or_cached_models(prov, dock.cfg, dock.model_cache);
                models
                    .into_iter()
                    .filter(|m| mf.is_empty() || m.id.to_ascii_lowercase().contains(&mf))
                    .take(8)
                    .map(|m| {
                        let tag = match m.supports_thinking {
                            Some(true) => "thinking",
                            Some(false) => "fast",
                            None => "model",
                        };
                        let full = format!("{prov}:{}", m.id);
                        PopupItem {
                            label: m.id,
                            desc: tag.to_string(),
                            tab_fill: format!("/model {full}"),
                            enter_submit: format!("/model {full}"),
                        }
                    })
                    .collect()
            } else {
                let q = rest.trim().to_ascii_lowercase();
                ordered_model_root_items(dock.cfg)
                    .into_iter()
                    .filter(|it| q.is_empty() || it.label.to_ascii_lowercase().contains(&q))
                    .take(8)
                    .collect()
            }
        }
        "/effort" => {
            let q = rest.trim().to_ascii_lowercase();
            dock.effort_levels
                .iter()
                .filter(|l| q.is_empty() || l.to_ascii_lowercase().contains(&q))
                .map(|l| {
                    let desc = if l.eq_ignore_ascii_case("fast") {
                        "Thinking OFF (lowest latency)".to_string()
                    } else if l == dock.effort {
                        "Thinking ON [active]".to_string()
                    } else {
                        "Thinking ON".to_string()
                    };
                    PopupItem {
                        label: l.clone(),
                        desc,
                        tab_fill: format!("/effort {l}"),
                        enter_submit: format!("/effort {l}"),
                    }
                })
                .collect()
        }
        "/permissions" => {
            let q = rest.trim().to_ascii_lowercase();
            [
                tools::PermissionMode::Auto,
                tools::PermissionMode::Manual,
                tools::PermissionMode::AcceptEdits,
                tools::PermissionMode::Plan,
            ]
            .into_iter()
            .filter(|m| q.is_empty() || m.as_str().contains(&q))
            .map(|m| PopupItem {
                label: m.as_str().to_string(),
                desc: if m == *dock.perm {
                    format!("{} [active]", m.description())
                } else {
                    m.description().to_string()
                },
                tab_fill: format!("/permissions {}", m.as_str()),
                enter_submit: format!("/permissions {}", m.as_str()),
            })
            .collect()
        }
        "/access" => {
            let q = rest.trim().to_ascii_lowercase();
            [tools::AccessLevel::Strict, tools::AccessLevel::Auto, tools::AccessLevel::Full]
                .into_iter()
                .filter(|a| q.is_empty() || a.as_str().contains(&q))
                .map(|a| PopupItem {
                    label: a.as_str().to_string(),
                    desc: if a == *dock.access {
                        format!("{} [active]", a.description())
                    } else {
                        a.description().to_string()
                    },
                    tab_fill: format!("/access {}", a.as_str()),
                    enter_submit: format!("/access {}", a.as_str()),
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

fn is_user_msg(m: &Message) -> bool {
    matches!(m, Message::User(_) | Message::UserMultimodal { .. })
}

fn inspect_or_edit_chip(store: &mut PasteStore, chip: &str, p: Palette) -> String {
    if let Some(body) = store.get_text(chip).map(str::to_string) {
        let preview = if body.len() > 4000 {
            let mut cut = 4000;
            while !body.is_char_boundary(cut) {
                cut -= 1;
            }
            format!("{}... ({} bytes total)", &body[..cut], body.len())
        } else {
            body.clone()
        };
        print!(
            "\r\n{}--- Inspect {chip} ({} bytes) ---{}\r\n{}\r\n{}Enter replacement text (blank keeps unchanged):{} ",
            p.accent,
            body.len(),
            p.reset,
            term_safe(&preview),
            p.muted,
            p.reset
        );
        let _ = io::stdout().flush();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_ok() {
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            if !trimmed.is_empty() && trimmed != "/keep" {
                store.update_text(chip, trimmed.to_string());
                return format!("Updated {chip} ({} bytes)", trimmed.len());
            }
        }
        return format!("Kept {chip} unchanged");
    }
    store
        .describe(chip)
        .unwrap_or_else(|| format!("{chip} (no metadata)"))
}

fn read_interactive_input(
    dock: &mut DockState<'_>,
    history_inputs: &[String],
    gem_pos: &mut Option<(i16, i16)>,
    blink_star: &mut bool,
    paste_store: &mut PasteStore,
) -> Result<Option<String>, String> {
    let p = dock.palette;
    let Some(first_guard) = platform_console::RawInputGuard::enter() else {
        print!("{}peridot>{} ", p.accent, p.reset);
        let _ = io::stdout().flush();
        let mut line = String::new();
        let n = io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        return Ok(Some(line.trim().to_string()));
    };
    let mut guard = Some(first_guard);

    let (width, height) = platform_console::terminal_size();
    let use_bottom = dock.bottom_dock && !p.reset.is_empty() && height >= 12;
    let mut ed = LineEditor::default();
    let mut popup_idx: usize = 0;
    let mut popup_dismissed = false;
    let mut ctrl_c_armed = false;
    let mut hist_idx: Option<usize> = None;
    let mut in_bracketed_paste = false;
    let mut paste_buf = String::new();
    let mut hint: Option<String> = None;
    let mut drawn_popup_rows: u16 = 0;

    let clear_upward_popup = |rows: &mut u16, scroll_bottom: u16| {
        if *rows == 0 {
            return;
        }
        let start = scroll_bottom.saturating_sub(*rows - 1).max(1);
        for r in start..=scroll_bottom {
            print!("\x1b[{r};1H\x1b[2K");
        }
        *rows = 0;
    };

    let render = |ed: &LineEditor,
                      popup_idx: usize,
                      popup_dismissed: bool,
                      hint: Option<&str>,
                      dock: &mut DockState<'_>,
                      drawn_popup_rows: &mut u16| {
        let text = ed.as_string();
        let matches = if popup_dismissed {
            Vec::new()
        } else {
            build_popup_items(&text, dock)
        };

        if !use_bottom {
            print!("\r\x1b[J");
            let mut effective_hint = hint;
            if ed.selected_all && !text.is_empty() {
                if p.reset.is_empty() {
                    print!("{}peridot>{} {}", p.accent, p.reset, text);
                    if effective_hint.is_none() {
                        effective_hint = Some("All text selected (Ctrl+C copy, Ctrl+X cut, Backspace clear)");
                    }
                } else {
                    print!("{}peridot>{} \x1b[7m{}\x1b[27m", p.accent, p.reset, text);
                }
            } else {
                print!("{}peridot>{} {}", p.accent, p.reset, text);
            }
            let mut below = 0usize;
            if !matches.is_empty() {
                let sel = popup_idx.min(matches.len() - 1);
                for (i, it) in matches.iter().enumerate() {
                    let desc: String = it.desc.chars().take(48).collect();
                    if i == sel {
                        print!("\n  {}> {:<18}{} {}{}{}", p.secondary, it.label, p.reset, p.text, desc, p.reset);
                    } else {
                        print!("\n    {}{:<18}{} {}{}{}", p.muted, it.label, p.reset, p.muted, desc, p.reset);
                    }
                    below += 1;
                }
            }
            if let Some(h_msg) = effective_hint {
                print!("\n  {}{}{}", p.muted, h_msg, p.reset);
                below += 1;
            }
            let cursor_col = 9 + ed.cursor;
            if below > 0 {
                print!("\x1b[{}A", below);
            }
            print!("\r\x1b[{}C", cursor_col);
            let _ = io::stdout().flush();
            return;
        }

        let scroll_bottom = height.saturating_sub(4);
        let row_rule = scroll_bottom + 1;
        let row_prompt = scroll_bottom + 2;
        let row_status = scroll_bottom + 3;
        let row_disclaimer = scroll_bottom + 4;

        clear_upward_popup(drawn_popup_rows, scroll_bottom);

        let mut extra_lines: Vec<String> = Vec::new();
        if !matches.is_empty() {
            let sel = popup_idx.min(matches.len() - 1);
            for (i, it) in matches.iter().enumerate() {
                let desc: String = it.desc.chars().take(width.saturating_sub(26) as usize).collect();
                if i == sel {
                    extra_lines.push(format!("  {}> {:<18}{} {}{}{}", p.secondary, it.label, p.reset, p.text, desc, p.reset));
                } else {
                    extra_lines.push(format!("    {}{:<18}{} {}{}{}", p.muted, it.label, p.reset, p.muted, desc, p.reset));
                }
            }
        }
        if let Some(h_msg) = hint {
            extra_lines.push(format!("  {}{}{}", p.muted, h_msg, p.reset));
        }
        let max_up = scroll_bottom.saturating_sub(1) as usize;
        if extra_lines.len() > max_up {
            extra_lines.truncate(max_up);
        }
        if !extra_lines.is_empty() {
            let n = extra_lines.len() as u16;
            let start_row = scroll_bottom - n + 1;
            for (i, line) in extra_lines.iter().enumerate() {
                let r = start_row + i as u16;
                print!("\x1b[{r};1H\x1b[2K{line}");
            }
            *drawn_popup_rows = n;
        }

        let max_cols = width.saturating_sub(1) as usize;
        let rule = "─".repeat(max_cols);
        print!("\x1b[{row_rule};1H\x1b[2K{}{}{}", p.muted, rule, p.reset);
        let prompt_avail = width.saturating_sub(10).max(1) as usize;
        let (vis_text, vis_cursor) = horizontal_window(&text, ed.cursor, prompt_avail);
        if ed.selected_all && !vis_text.is_empty() {
            print!("\x1b[{row_prompt};1H\x1b[2K{}peridot>{} \x1b[7m{}\x1b[27m", p.accent, p.reset, vis_text);
        } else {
            print!("\x1b[{row_prompt};1H\x1b[2K{}peridot>{} {}", p.accent, p.reset, vis_text);
        }

        let think_tag = if dock.thinking_on { "thinking" } else { "fast" };
        let left_seg = "  ? help · shift+tab perm  ·  ";
        let perm_seg = dock.perm.as_str();
        let rest_seg = format!(
            " · {} · {}:{} · {} ({})",
            dock.access.as_str(),
            dock.provider_name,
            dock.model_label,
            dock.effort,
            think_tag
        );
        let mut rem = max_cols;
        let left_clip = clip_chars(left_seg, rem);
        rem = rem.saturating_sub(left_clip.chars().count());
        let perm_clip = clip_chars(perm_seg, rem);
        rem = rem.saturating_sub(perm_clip.chars().count());
        let rest_clip = clip_chars(&rest_seg, rem);
        print!(
            "\x1b[{row_status};1H\x1b[2K{}{}{}{}{}{}{}{}",
            p.muted, left_clip, p.reset, p.accent, perm_clip, p.reset, p.muted, rest_clip
        );
        print!("{}", p.reset);

        let disc_clip = clip_chars(DISCLAIMER_TEXT, width.saturating_sub(3) as usize);
        print!("\x1b[{row_disclaimer};1H\x1b[2K  {}{}{}", p.muted, disc_clip, p.reset);

        let col_1based = 10 + vis_cursor;
        print!("\x1b[{row_prompt};{col_1based}H");
        let _ = io::stdout().flush();
    };

    render(&ed, popup_idx, popup_dismissed, hint.as_deref(), dock, &mut drawn_popup_rows);

    let mut events = Vec::new();
    let blink_interval = std::time::Duration::from_millis(1000);
    let mut next_blink = std::time::Instant::now() + blink_interval;
    loop {
        events.clear();
        let wait_ms = if gem_pos.is_some() {
            let rem = next_blink.saturating_duration_since(std::time::Instant::now());
            Some(rem.as_millis().max(1).min(u32::MAX as u128) as u32)
        } else {
            None
        };
        let got_input = guard.as_ref().is_some_and(|g| g.wait_or_read(wait_ms, &mut events));
        if gem_pos.is_some() && (!got_input || std::time::Instant::now() >= next_blink) {
            *blink_star = !*blink_star;
            if let Some(pos) = *gem_pos {
                platform_console::write_gem_core_char(pos, *blink_star, p);
            }
            next_blink = std::time::Instant::now() + blink_interval;
        }
        if !got_input || events.is_empty() {
            continue;
        }

        let mut dirty = false;
        for ev in events.drain(..) {
            let text_now = ed.as_string();
            let matches = if popup_dismissed {
                Vec::new()
            } else {
                build_popup_items(&text_now, dock)
            };

            if in_bracketed_paste {
                match ev {
                    InputEvent::PasteEnd => {
                        in_bracketed_paste = false;
                        ed.snapshot_undo();
                        if PasteStore::should_chip_text(&paste_buf) {
                            let (chip, trunc) = paste_store.insert_text(&paste_buf);
                            ed.insert_str(&chip);
                            hint = Some(if trunc {
                                format!("Pasted {chip} (truncated to 2 MiB) — Up to inspect/edit")
                            } else {
                                format!("Pasted {chip} — Up to inspect/edit")
                            });
                        } else {
                            ed.insert_str(&paste_buf);
                        }
                        paste_buf.clear();
                        popup_idx = 0;
                        popup_dismissed = false;
                        dirty = true;
                    }
                    InputEvent::Char(ch) => {
                        if paste_buf.len() < paste::MAX_PASTED_TEXT_BYTES {
                            paste_buf.push(ch);
                        }
                    }
                    InputEvent::Enter => {
                        if paste_buf.len() < paste::MAX_PASTED_TEXT_BYTES {
                            paste_buf.push('\n');
                        }
                    }
                    InputEvent::Tab => {
                        if paste_buf.len() < paste::MAX_PASTED_TEXT_BYTES {
                            paste_buf.push('\t');
                        }
                    }
                    _ => {}
                }
                continue;
            }

            match ev {
                InputEvent::PasteStart => {
                    in_bracketed_paste = true;
                    paste_buf.clear();
                }
                InputEvent::PasteEnd => {}
                InputEvent::ShiftTab => {
                    *dock.perm = dock.perm.cycle_next();
                    ctrl_c_armed = false;
                    hint = Some(format!("permissions -> {} (access: {})", dock.perm.as_str(), dock.access.as_str()));
                    dirty = true;
                }
                InputEvent::CtrlA | InputEvent::CmdA => {
                    ed.select_all();
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::CmdZ => {
                    if ed.undo() {
                        dirty = true;
                    }
                }
                InputEvent::CmdShiftZ => {
                    if ed.redo() {
                        dirty = true;
                    }
                }
                InputEvent::CtrlD => {
                    if ed.is_empty() {
                        if use_bottom {
                            clear_upward_popup(&mut drawn_popup_rows, height.saturating_sub(4));
                        } else {
                            print!("\r\x1b[J\n");
                        }
                        let _ = io::stdout().flush();
                        return Ok(None);
                    }
                }
                InputEvent::CtrlC | InputEvent::CmdC => {
                    if ed.selected_all && !ed.is_empty() {
                        let _ = platform_console::set_clipboard_text(&ed.as_string());
                        ed.selected_all = false;
                        ctrl_c_armed = false;
                        hint = Some("Copied prompt to clipboard".into());
                        dirty = true;
                    } else if !ed.is_empty() {
                        ed.clear();
                        popup_idx = 0;
                        popup_dismissed = false;
                        ctrl_c_armed = false;
                        hint = Some("Cleared input (press Ctrl+C twice or type 'exit' to quit)".into());
                        dirty = true;
                    } else if ctrl_c_armed {
                        if use_bottom {
                            clear_upward_popup(&mut drawn_popup_rows, height.saturating_sub(4));
                        } else {
                            print!("\r\x1b[J\n");
                        }
                        let _ = io::stdout().flush();
                        return Ok(None);
                    } else {
                        ctrl_c_armed = true;
                        hint = Some("Press Ctrl+C again or type 'exit' to quit".into());
                        dirty = true;
                    }
                }
                InputEvent::CtrlX | InputEvent::CmdX => {
                    if !ed.is_empty() {
                        ed.snapshot_undo();
                        let _ = platform_console::set_clipboard_text(&ed.as_string());
                        ed.clear();
                        popup_idx = 0;
                        popup_dismissed = false;
                        hint = Some("Cut prompt to clipboard".into());
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                }
                InputEvent::CtrlV | InputEvent::CmdV => {
                    ed.snapshot_undo();
                    if let Some(clip) = platform_console::get_clipboard_text().filter(|s| !s.is_empty()) {
                        if PasteStore::should_chip_text(&clip) {
                            let (chip, trunc) = paste_store.insert_text(&clip);
                            ed.insert_str(&chip);
                            hint = Some(if trunc {
                                format!("Pasted {chip} (truncated to 2 MiB) — Up to inspect/edit")
                            } else {
                                format!("Pasted {chip} — Up to inspect/edit")
                            });
                        } else {
                            ed.insert_str(&clip);
                            hint = None;
                        }
                        popup_idx = 0;
                        popup_dismissed = false;
                        dirty = true;
                    } else if let Some((mime, bytes)) = paste::get_clipboard_image() {
                        let chip = paste_store.insert_image(&mime, &bytes);
                        ed.insert_str(&chip);
                        popup_idx = 0;
                        popup_dismissed = false;
                        hint = Some(format!("Attached {chip} ({mime}, {} bytes) — Up to inspect", bytes.len()));
                        dirty = true;
                    } else {
                        hint = Some(paste::platform_shortcut_hint().into());
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                }
                InputEvent::AltV => {
                    if let Some((mime, bytes)) = paste::get_clipboard_image() {
                        ed.snapshot_undo();
                        let chip = paste_store.insert_image(&mime, &bytes);
                        ed.insert_str(&chip);
                        popup_idx = 0;
                        popup_dismissed = false;
                        hint = Some(format!("Attached {chip} ({mime}, {} bytes) — Up to inspect", bytes.len()));
                    } else {
                        hint = Some("No image in clipboard (macOS: pngpaste or screenshot to clipboard)".into());
                    }
                    ctrl_c_armed = false;
                    dirty = true;
                }
                InputEvent::CtrlW => {
                    if ed.delete_word_back() {
                        popup_idx = 0;
                        popup_dismissed = false;
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                    hint = None;
                }
                InputEvent::CtrlU => {
                    if ed.clear_to_start() {
                        popup_idx = 0;
                        popup_dismissed = false;
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                    hint = None;
                }
                InputEvent::CtrlK => {
                    if ed.clear_to_end() {
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                    hint = None;
                }
                InputEvent::CtrlL => {
                    print!("\x1b[2J\x1b[H");
                    let _ = io::stdout().flush();
                    *gem_pos = None;
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::Left => {
                    ed.move_left();
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::Right => {
                    ed.move_right();
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::WordLeft => {
                    ed.move_word_left();
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::WordRight => {
                    ed.move_word_right();
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::Home => {
                    ed.move_home();
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::End => {
                    ed.move_end();
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::Delete => {
                    if ed.delete() {
                        popup_idx = 0;
                        popup_dismissed = false;
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                    hint = None;
                }
                InputEvent::Up => {
                    if !matches.is_empty() {
                        popup_idx = if popup_idx == 0 { matches.len() - 1 } else { popup_idx - 1 };
                        hint = None;
                    } else if let Some(chip) = paste_store.first_chip_in(&text_now) {
                        drop(guard.take());
                        let msg = inspect_or_edit_chip(paste_store, &chip, p);
                        guard = platform_console::RawInputGuard::enter();
                        if guard.is_none() {
                            return Ok(Some(text_now));
                        }
                        hint = Some(msg);
                    } else if !history_inputs.is_empty() {
                        let next_i = match hist_idx {
                            None => history_inputs.len() - 1,
                            Some(0) => 0,
                            Some(i) => i - 1,
                        };
                        hist_idx = Some(next_i);
                        ed.set_text(&history_inputs[next_i]);
                        hint = None;
                    }
                    ctrl_c_armed = false;
                    dirty = true;
                }
                InputEvent::Down => {
                    if !matches.is_empty() {
                        popup_idx = (popup_idx + 1) % matches.len();
                    } else if let Some(i) = hist_idx {
                        if i + 1 < history_inputs.len() {
                            hist_idx = Some(i + 1);
                            ed.set_text(&history_inputs[i + 1]);
                        } else {
                            hist_idx = None;
                            ed.clear();
                        }
                    }
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
                InputEvent::Tab => {
                    if !matches.is_empty() {
                        let sel = popup_idx.min(matches.len() - 1);
                        ed.set_text(&matches[sel].tab_fill);
                        popup_idx = 0;
                        popup_dismissed = false;
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                    hint = None;
                }
                InputEvent::Esc => {
                    if !matches.is_empty() {
                        popup_dismissed = true;
                        dirty = true;
                    } else if !ed.is_empty() {
                        ed.clear();
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                    hint = None;
                }
                InputEvent::Backspace => {
                    if ed.backspace() {
                        popup_idx = 0;
                        popup_dismissed = false;
                        dirty = true;
                    }
                    ctrl_c_armed = false;
                    hint = None;
                }
                InputEvent::Enter => {
                    let submitted = if !matches.is_empty() {
                        let sel = popup_idx.min(matches.len() - 1);
                        matches[sel].enter_submit.clone()
                    } else {
                        ed.as_string().trim().to_string()
                    };
                    if use_bottom {
                        let scroll_bottom = height.saturating_sub(4);
                        clear_upward_popup(&mut drawn_popup_rows, scroll_bottom);
                        print!("\x1b[{scroll_bottom};1H\n{}peridot>{} {}\n", p.accent, p.reset, submitted);
                    } else {
                        print!("\r\x1b[J");
                        println!("{}peridot>{} {}", p.accent, p.reset, submitted);
                    }
                    let _ = io::stdout().flush();
                    return Ok(Some(submitted));
                }
                InputEvent::Char(ch) => {
                    ed.insert_char(ch);
                    popup_idx = 0;
                    popup_dismissed = false;
                    hist_idx = None;
                    ctrl_c_armed = false;
                    hint = None;
                    dirty = true;
                }
            }
        }
        if dirty {
            render(&ed, popup_idx, popup_dismissed, hint.as_deref(), dock, &mut drawn_popup_rows);
        }
    }
}

/// Resolve `/model <arg>` intelligently: supports `"local"`, provider names (`/model nim`),
/// `provider:model`, model prefixes, or plain model ids.
pub fn resolve_model_shortcut(
    arg: &str,
    current_provider: &str,
    cfg: &BTreeMap<String, String>,
) -> (String, Option<String>) {
    let trimmed = arg.trim();
    if trimmed.eq_ignore_ascii_case("local") {
        let def = cfg.get("defaults.provider").map(String::as_str).unwrap_or("llama-server");
        let target = if engine::is_local_kind(def) { def } else { "llama-server" };
        return (target.to_string(), None);
    }
    let is_provider = |name: &str| {
        setup::known_provider_ids().contains(&name) || cfg.contains_key(&format!("providers.{name}.kind"))
    };
    if let Some((prov, model)) = trimmed.split_once(':') {
        let p_norm = if prov.eq_ignore_ascii_case("local") {
            "llama-server"
        } else {
            prov
        };
        if is_provider(p_norm) {
            let m = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
            return (p_norm.to_string(), m);
        }
    }
    if is_provider(trimmed) {
        return (trimmed.to_string(), None);
    }
    if trimmed.starts_with("nvidia/") || trimmed.starts_with("mistralai/") {
        return ("nim".into(), Some(trimmed.into()));
    }
    if trimmed.starts_with("claude-") {
        return ("anthropic".into(), Some(trimmed.into()));
    }
    if trimmed.starts_with("gpt-") || trimmed.starts_with("o1") || trimmed.starts_with("o3") || trimmed.starts_with("o4") {
        return ("openai".into(), Some(trimmed.into()));
    }
    if trimmed.starts_with("gemini-") {
        return ("gemini".into(), Some(trimmed.into()));
    }
    (current_provider.to_string(), Some(trimmed.to_string()))
}

/// Audit #5: Clear provider-specific raw blocks when switching between providers so Anthropic/Gemini never collide.
pub use llm::sanitize_history_on_provider_switch;

/// Audit #6: Choose a compaction boundary that keeps every `ToolUse -> ToolResults` pair intact.
pub fn safe_compact_split(history: &[Message], keep_tail: usize) -> usize {
    if history.is_empty() {
        return 0;
    }
    let mut split = history.len().saturating_sub(keep_tail);
    while split > 0 && !is_user_msg(&history[split]) {
        split -= 1;
    }
    split
}

/// Compact `history` at `split` while preserving strict User -> Assistant alternation.
/// An empty or cut-off summary is refused and `history` stays as it was.
pub fn apply_compaction(history: &mut Vec<Message>, split: usize, summary: &llm::ChatResponse) -> Result<(), String> {
    let text = summary.text.trim();
    if text.is_empty() || summary.stop == llm::Stop::MaxTokens {
        let why = if text.is_empty() { "empty" } else { "cut off" };
        return Err(format!("the summary came back {why}; history kept"));
    }
    let tail = history.split_off(split);
    let needs_ack = tail.first().map(is_user_msg).unwrap_or(false);
    history.clear();
    history.push(Message::User(format!("[Compacted session summary]\n{text}")));
    if needs_ack {
        history.push(Message::Assistant {
            text: "Understood. Continuing from the compacted summary.".into(),
            tool_calls: Vec::new(),
            raw: None,
        });
    }
    history.extend(tail);
    Ok(())
}

/// Extract `<skill_name>` if `path` (resolved against `root` when relative) points to `.../skills/<skill_name>/SKILL.md`.
pub fn extract_skill_name_from_path(path: &str, root: &Path) -> Option<String> {
    let raw = Path::new(path);
    let resolved = if raw.is_absolute() { raw.to_path_buf() } else { root.join(raw) };
    let fname = resolved.file_name()?.to_str()?;
    if !fname.eq_ignore_ascii_case("SKILL.md") {
        return None;
    }
    let skill_dir = resolved.parent()?;
    let skill_name = skill_dir.file_name()?.to_str()?.to_string();
    let skills_root = skill_dir.parent()?;
    if skills_root.file_name()?.to_str()? != "skills" {
        return None;
    }
    Some(skill_name)
}

struct ActiveRuntime {
    provider_name: String,
    kind: String,
    model: Option<String>,
    base_url: Option<String>,
    provider: Option<Box<dyn llm::Provider>>,
    _engine: Option<engine::RunningEngine>,
    ready_err: Option<String>,
}

fn prepare_runtime(
    provider_name: &str,
    model_override: Option<String>,
    base_url_override: Option<String>,
    cfg: &BTreeMap<String, String>,
    workspace_root: &Path,
    p: Palette,
) -> ActiveRuntime {
    let spec = crate::resolve_provider_spec(cfg, Some(provider_name.to_string()), model_override, base_url_override);
    let is_local = engine::is_local_kind(&spec.kind);
    let mut running_engine = None;

    if is_local {
        let local_url = spec
            .base_url
            .clone()
            .unwrap_or_else(|| llm::defaults::LOCAL_URL.to_string());
        match engine::ensure_local_engine(&local_url, cfg, workspace_root, &mut |msg| {
            eprintln!("{}[engine]{} {}", p.accent, p.reset, term_safe(msg));
        }) {
            Ok(eng) => running_engine = Some(eng),
            Err(e) => {
                return ActiveRuntime {
                    provider_name: spec.name,
                    kind: spec.kind,
                    model: spec.model,
                    base_url: spec.base_url,
                    provider: None,
                    _engine: None,
                    ready_err: Some(e),
                };
            }
        }
    }

    let on = |k: &str| cfg.get(k).map(|v| v != "false").unwrap_or(true);
    match llm::provider(
        &spec.kind,
        spec.model.as_deref(),
        spec.base_url.as_deref(),
        on("cloud.enabled"),
        spec.env_key.as_deref(),
    ) {
        Ok(prov) => ActiveRuntime {
            provider_name: spec.name,
            kind: spec.kind,
            model: spec.model,
            base_url: spec.base_url,
            provider: Some(prov),
            _engine: running_engine,
            ready_err: None,
        },
        Err(e) => ActiveRuntime {
            provider_name: spec.name,
            kind: spec.kind,
            model: spec.model,
            base_url: spec.base_url,
            provider: None,
            _engine: running_engine,
            ready_err: Some(e.to_string()),
        },
    }
}

fn default_model_label(kind: &str, model: Option<&str>) -> String {
    if let Some(m) = model {
        return m.to_string();
    }
    match kind {
        "nim" => llm::defaults::NIM_MODEL.to_string(),
        "anthropic" => llm::defaults::ANTHROPIC_MODEL.to_string(),
        "openai" => llm::defaults::OPENAI_MODEL.to_string(),
        "gemini" => llm::defaults::GEMINI_MODEL.to_string(),
        _ => "default".to_string(),
    }
}

fn refresh_effort_state(
    runtime: &ActiveRuntime,
    cfg: &BTreeMap<String, String>,
    model_cache: &BTreeMap<String, Vec<llm::models::ModelInfo>>,
    current_effort: &str,
) -> (llm::effort::EffortProfile, String, bool) {
    let model_id = default_model_label(&runtime.kind, runtime.model.as_deref());
    let live_thinking = model_cache
        .get(&runtime.provider_name)
        .and_then(|list| list.iter().find(|m| m.id == model_id))
        .and_then(|m| m.supports_thinking);
    let overrides = llm::effort::overrides_from_config(cfg);
    let profile = llm::effort::resolve_effort_profile(&runtime.kind, &model_id, live_thinking, &overrides);
    let chosen = if profile.levels.iter().any(|l| l.eq_ignore_ascii_case(current_effort)) {
        current_effort.to_ascii_lowercase()
    } else {
        profile.default_level.clone()
    };
    let thinking_on = llm::effort::thinking_enabled(&chosen, profile.supports_thinking);
    (profile, chosen, thinking_on)
}

fn interactive_model_menu(
    runtime: &ActiveRuntime,
    cfg: &BTreeMap<String, String>,
    model_cache: &mut BTreeMap<String, Vec<llm::models::ModelInfo>>,
) -> Result<Option<(String, Option<String>)>, String> {
    let items = ordered_model_root_items(cfg);
    let choices: Vec<setup::Choice> = items
        .iter()
        .map(|it| {
            let id = it
                .enter_submit
                .strip_prefix("/model ")
                .unwrap_or(&it.label)
                .to_string();
            setup::Choice::new(&id, &it.label, &it.desc)
        })
        .collect();
    let def_idx = choices
        .iter()
        .position(|c| c.id == runtime.provider_name)
        .unwrap_or(0);
    let Some(pick) = setup::pick_one("Select provider or favorited model:", &choices, def_idx) else {
        return Ok(None);
    };
    let chosen = &choices[pick].id;
    if chosen.contains(':') {
        let (p, m) = resolve_model_shortcut(chosen, &runtime.provider_name, cfg);
        return Ok(Some((p, m)));
    }
    let models = fetch_or_cached_models(chosen, cfg, model_cache);
    let mut m_choices: Vec<setup::Choice> = models
        .iter()
        .map(|m| {
            let tag = match m.supports_thinking {
                Some(true) => "thinking supported",
                Some(false) => "fast (no thinking)",
                None => "live / curated model",
            };
            setup::Choice::new(&m.id, &m.id, tag)
        })
        .collect();
    m_choices.push(setup::Choice::new("__default__", "Use provider default", "Clear explicit model override"));
    let m_def = runtime
        .model
        .as_deref()
        .and_then(|cur| m_choices.iter().position(|c| c.id == cur))
        .unwrap_or(0);
    let resolved_prov = resolve_model_shortcut(chosen, &runtime.provider_name, cfg).0;
    let chosen_model = match setup::pick_one(&format!("Select model for {resolved_prov}:"), &m_choices, m_def) {
        Some(i) if m_choices[i].id == "__default__" => None,
        Some(i) => Some(m_choices[i].id.clone()),
        None => return Ok(None),
    };
    Ok(Some((resolved_prov, chosen_model)))
}

fn undo_last_exchange(history: &mut Vec<Message>) -> usize {
    let before = history.len();
    while let Some(last) = history.last() {
        let is_user = is_user_msg(last);
        history.pop();
        if is_user {
            break;
        }
    }
    before.saturating_sub(history.len())
}

fn checkpoint_store_for(cfg: &BTreeMap<String, String>, checkpoint_id: &str) -> tools::checkpoint::CheckpointStore {
    tools::checkpoint::CheckpointStore::new(crate::data_dir(cfg).join("checkpoints").join(checkpoint_id))
}

fn resolve_checkpoint_path_filter(canon_root: &Path, raw: &str) -> PathBuf {
    let joined = if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        canon_root.join(raw)
    };
    tools::resolve_normalized(&joined).unwrap_or(joined)
}

fn parse_restore_args(rest: &str, canon_root: &Path) -> Result<(String, Option<PathBuf>, bool), String> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let force = tokens.iter().any(|&t| t == "--force");
    let pos: Vec<&str> = tokens.into_iter().filter(|&t| t != "--force").collect();
    if pos.is_empty() || pos.len() > 2 {
        return Err("usage: /restore <cp-id|last> [path] [--force]".into());
    }
    let target = pos[0].to_string();
    let path_filter = pos.get(1).map(|p| resolve_checkpoint_path_filter(canon_root, p));
    Ok((target, path_filter, force))
}

fn print_restore_report(rep: &tools::checkpoint::RestoreReport, p: Palette) {
    if rep.restored.is_empty() && rep.conflicts.is_empty() && rep.secret_skipped.is_empty() {
        println!("{}[restore]{} {} had no files to restore", p.muted, p.reset, rep.cp_id);
        return;
    }
    for f in &rep.restored {
        let verb = match f.action {
            tools::checkpoint::RestoreAction::Restored => "restored",
            tools::checkpoint::RestoreAction::RemovedNewFile => "removed new file",
            tools::checkpoint::RestoreAction::AlreadyAbsent => "already absent",
        };
        println!("{}[restore]{} {} ({}): {}", p.accent, p.reset, rep.cp_id, verb, term_safe(&f.path));
    }
    for c in &rep.conflicts {
        println!(
            "{}[conflict]{} {}: {} (left untouched; use --force to override)",
            p.error,
            p.reset,
            term_safe(&c.path),
            term_safe(&c.reason)
        );
    }
    for s in &rep.secret_skipped {
        println!(
            "{}[secret]{} {}: secret_skipped (never stored or automatically restored)",
            p.muted,
            p.reset,
            term_safe(s)
        );
    }
}

fn undo_with_changes(
    history: &mut Vec<Message>,
    session: &mut Option<agent::session::Session>,
    store: &tools::checkpoint::CheckpointStore,
) -> (usize, Result<tools::checkpoint::RestoreReport, String>) {
    let removed = if history.is_empty() {
        0
    } else {
        *session = None;
        undo_last_exchange(history)
    };
    let restore_res = store.restore("last", None, false);
    (removed, restore_res)
}

#[allow(clippy::too_many_arguments)]
fn format_context_report(
    mode: Option<&str>,
    target: Option<&str>,
    canon_root: &Path,
    mem_cfg: &pmem::MemoryConfig,
    is_local: bool,
    heart: &str,
    mind_snap: &str,
    docs: &str,
    profile: &str,
    discovered_skills: &[agent::skills::SkillMeta],
    skills_cat: &str,
    tools_list: &[llm::ToolSpec],
    history: &[Message],
    usage_tracker: &UsageTracker,
    max_tokens: i64,
    prune_batch: usize,
) -> String {
    let last_user = history
        .iter()
        .rev()
        .find_map(|m| match m {
            Message::User(s) | Message::UserMultimodal { text: s, .. } => Some(agent::prompts::strip_guidance(s)),
            _ => None,
        })
        .unwrap_or("");
    let ws_exts_owned = crate::collect_workspace_exts(canon_root);
    let ws_exts: Vec<&str> = ws_exts_owned.iter().map(String::as_str).collect();
    let tool_names: Vec<&str> = tools_list.iter().map(|t| t.name.as_str()).collect();
    let assembled = agent::system_prompt_sections_for_context(
        &agent::prompts::PromptContext {
            provider_kind: if is_local { "llama-server" } else { "other" },
            model: None,
            runtime: if is_local {
                agent::prompts::RuntimeProfile::Local
            } else {
                agent::prompts::RuntimeProfile::Cloud
            },
            user_prompt: last_user,
            workspace_exts: &ws_exts,
            tool_names: &tool_names,
            allow_diffusion: false,
        },
        heart,
        mind_snap,
        docs,
        profile,
        skills_cat,
    );
    let sections = assembled.sections;
    let sys_bytes: usize = sections.iter().map(|(_, s)| s.len()).sum();
    let tools_bytes = agent::tool_schema_bytes(tools_list);
    let history_json = export_history_json(history);
    let history_bytes = history_json.len();
    let dummy_req = llm::ChatRequest {
        system: String::new(),
        messages: history.to_vec(),
        tools: Vec::new(),
        max_tokens,
        effort: None,
        thinking: false,
        cache: false,
    };
    let (pruned_req, prune_stats) = agent::prune_request_batched(&dummy_req, prune_batch);
    let pruned_history_bytes = export_history_json(&pruned_req.messages).len();
    let cap_notices = agent::context_cap_notices(heart, docs, profile, discovered_skills, skills_cat, is_local);
    let split = safe_compact_split(history, 2);

    let est = |bytes: usize| -> usize {
        if bytes == 0 {
            0
        } else {
            ((bytes as f64) / 3.8).ceil().max(1.0) as usize
        }
    };

    if matches!(mode, Some("explain")) {
        let Some(sec) = target.map(str::trim).filter(|s| !s.is_empty()) else {
            return "usage: /context explain <section|fact-id>".into();
        };
        if let Some((name, body)) = sections.iter().find(|(k, _)| k.eq_ignore_ascii_case(sec)) {
            let mut out = format!(
                "Section '{name}': {} bytes, est. (bytes/3.8) = ~{} tokens\n",
                body.len(),
                est(body.len())
            );
            if !cap_notices.is_empty() {
                out.push_str(&format!("Cap notices: {}\n", cap_notices.join("; ")));
            }
            let preview: String = body.trim().chars().take(400).collect();
            out.push_str(&format!("Preview:\n{preview}"));
            return out;
        }
        if sec.eq_ignore_ascii_case("tools") {
            let names: Vec<&str> = tools_list.iter().map(|t| t.name.as_str()).collect();
            return format!(
                "Section 'tools': {} schemas, {} bytes, est. (bytes/3.8) = ~{} tokens\nTools: {}",
                tools_list.len(),
                tools_bytes,
                est(tools_bytes),
                names.join(", ")
            );
        }
        if sec.eq_ignore_ascii_case("history") {
            return format!(
                "Section 'history': {} messages, {} bytes raw ({} bytes after pruning), est. (bytes/3.8) = ~{} tokens\nPruneStats: total={} kept_full={} pruned={} bytes_saved={}; compact split idx={}",
                history.len(),
                history_bytes,
                pruned_history_bytes,
                est(pruned_history_bytes),
                prune_stats.total_results,
                prune_stats.kept_full,
                prune_stats.pruned,
                prune_stats.bytes_saved,
                split
            );
        }
        if mem_cfg.enabled {
            if let Ok(trace) = pmem::trace(canon_root, sec, false) {
                return trace;
            }
            if sec.eq_ignore_ascii_case("memory") || sec.eq_ignore_ascii_case("pmem") {
                return pmem::recall(canon_root, mem_cfg, None, None, None, None, None, false)
                    .unwrap_or_else(|e| format!("pmem recall unavailable: {e}"));
            }
        }
        return format!(
            "unknown context section '{sec}' (available: {}, tools, history, memory)",
            sections.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ")
        );
    }

    let mut lines = Vec::new();
    let total_est = est(sys_bytes + tools_bytes + pruned_history_bytes);
    lines.push(format!(
        "Context breakdown (all per-section token counts are est. (bytes/3.8)): total={} bytes (~{} est. tokens)",
        sys_bytes + tools_bytes + pruned_history_bytes,
        total_est
    ));
    lines.push(format!(
        "Prompt engine: runtime={} family={} dedup={} scenarios=[{}] assemble={}us",
        assembled.runtime.as_str(),
        assembled.provider_family.as_str(),
        assembled.dedup_applied,
        if assembled.matched_scenarios.is_empty() {
            "none".to_string()
        } else {
            assembled.matched_scenarios.join(", ")
        },
        assembled.elapsed_us
    ));
    for (name, body) in &sections {
        lines.push(format!(
            "  {:<18} {:>6} bytes  est. (bytes/3.8) ~{} tok",
            name,
            body.len(),
            est(body.len())
        ));
    }
    lines.push(format!(
        "  {:<18} {:>6} bytes  est. (bytes/3.8) ~{} tok ({} tools)",
        "tools_schema",
        tools_bytes,
        est(tools_bytes),
        tools_list.len()
    ));
    lines.push(format!(
        "  {:<18} {:>6} bytes  est. (bytes/3.8) ~{} tok ({} msgs; raw {} bytes)",
        "history_pruned",
        pruned_history_bytes,
        est(pruned_history_bytes),
        history.len(),
        history_bytes
    ));
    lines.push(format!(
        "  pruning: total_results={} kept_full={} pruned={} bytes_saved={} | compact_split={}/{}",
        prune_stats.total_results,
        prune_stats.kept_full,
        prune_stats.pruned,
        prune_stats.bytes_saved,
        split,
        history.len()
    ));
    if let Some(u) = usage_tracker.last_turn {
        let mut cached = u.cached_input.map(|c| format!(", cached={c}")).unwrap_or_default();
        if let Some(c) = u.cache_write {
            cached.push_str(&format!(", cache_write={c}"));
        }
        lines.push(format!(
            "  exact usage (last turn): input={}, output={}{} | session totals: input={}, output={}, cached={}",
            u.input,
            u.output,
            cached,
            usage_tracker.total_input,
            usage_tracker.total_output,
            usage_tracker.total_cached
        ));
    } else {
        lines.push("  exact usage: (none recorded yet this session)".into());
    }
    if !matches!(mode, Some("budget")) && !cap_notices.is_empty() {
        lines.push(format!("  cap notices: {}", cap_notices.join("; ")));
    } else if matches!(mode, Some("budget")) {
        lines.push(format!(
            "  budget: max_tokens={} | cap_notices={}",
            max_tokens,
            if cap_notices.is_empty() { "none".into() } else { cap_notices.join("; ") }
        ));
    }
    lines.join("\n")
}

fn export_history_json(history: &[Message]) -> String {
    let arr = pjson::Value::Arr(history.iter().map(Message::to_json).collect());
    pjson::dumps(&arr)
}

fn persist_theme(cfg: &mut BTreeMap<String, String>, theme_name: &str, p: Palette) {
    cfg.insert("ui.theme".into(), theme_name.into());
    let swatch = ThemeKind::from_name(theme_name)
        .map(ThemeKind::swatch)
        .unwrap_or_else(|| format!("{}■{} {}●{}", p.accent, p.reset, p.secondary, p.reset));
    if let Err(e) = home::write_config(cfg) {
        println!("{}[warn]{} could not save theme: {}", p.error, p.reset, term_safe(&e));
    } else {
        let mode = if p.is_light { "light" } else { "dark" };
        println!("{}[theme]{} {theme_name} ({mode}) {swatch} (saved)", p.accent, p.reset);
    }
}

fn persist_extra_workspaces(cfg: &mut BTreeMap<String, String>, roots: &[PathBuf]) -> Result<(), String> {
    if roots.len() <= 1 {
        cfg.remove("workspace.folders");
    } else {
        let joined = roots[1..]
            .iter()
            .map(|r| tools::show(r))
            .collect::<Vec<_>>()
            .join(";");
        cfg.insert("workspace.folders".into(), joined);
    }
    home::write_config(cfg).map(|_| ())
}

fn on_cfg(cfg: &BTreeMap<String, String>, k: &str) -> bool {
    cfg.get(k).map(|v| v != "false").unwrap_or(true)
}

#[derive(Debug, Clone, Copy, Default)]
struct UsageTracker {
    last_turn: Option<llm::Usage>,
    total_input: u64,
    total_output: u64,
    total_cached: u64,
}

impl UsageTracker {
    fn record(&mut self, input: u64, output: u64, cached_input: Option<u64>, cache_write: Option<u64>) {
        self.last_turn = Some(llm::Usage { input, output, cached_input, cache_write });
        self.total_input = self.total_input.saturating_add(input);
        self.total_output = self.total_output.saturating_add(output);
        self.total_cached = self.total_cached.saturating_add(cached_input.unwrap_or(0));
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

struct TurnCtx<'a> {
    canon_root: &'a Path,
    scratch: &'a Path,
    opts: &'a TuiOpts,
    shared_local_engine: Rc<RefCell<Option<engine::RunningEngine>>>,
    cfg: &'a BTreeMap<String, String>,
    mem_cfg: &'a pmem::MemoryConfig,
    discovered_skills: &'a [agent::skills::SkillMeta],
    heart: &'a str,
    mind_snap: &'a str,
    reuse_map: &'a str,
    docs: &'a str,
    profile: &'a str,
    perm: tools::PermissionMode,
    access: tools::AccessLevel,
    effort: &'a str,
    thinking_on: bool,
    attached_roots: &'a [PathBuf],
    sessions_dir: Option<&'a PathBuf>,
    checkpoint_id: &'a str,
    mcp_manager: Option<&'a Rc<tools::mcp::McpManager>>,
    palette: Palette,
}

fn execute_agent_turn(
    prompt_text: &str,
    tc: &TurnCtx<'_>,
    runtime: &mut ActiveRuntime,
    history: &mut Vec<Message>,
    session: &mut Option<agent::session::Session>,
    session_tool_calls: &mut usize,
    next_compact_hint_at: &mut usize,
    usage_tracker: &mut UsageTracker,
) {
    execute_agent_turn_with_images(
        prompt_text,
        &[],
        tc,
        runtime,
        history,
        session,
        session_tool_calls,
        next_compact_hint_at,
        usage_tracker,
    );
}

fn execute_agent_turn_with_images(
    prompt_text: &str,
    images: &[llm::ImagePart],
    tc: &TurnCtx<'_>,
    runtime: &mut ActiveRuntime,
    history: &mut Vec<Message>,
    session: &mut Option<agent::session::Session>,
    session_tool_calls: &mut usize,
    next_compact_hint_at: &mut usize,
    usage_tracker: &mut UsageTracker,
) {
    let p = tc.palette;
    if runtime.provider.is_none() {
        let pname = runtime.provider_name.clone();
        let m = runtime.model.clone();
        let bu = runtime.base_url.clone();
        *runtime = prepare_runtime(&pname, m, bu, tc.cfg, tc.canon_root, p);
    }
    let Some(ref provider) = runtime.provider else {
        println!(
            "{}[error]{} {}",
            p.error,
            p.reset,
            term_safe(runtime.ready_err.as_deref().unwrap_or("provider unavailable"))
        );
        return;
    };

    if session.is_none() {
        if let Some(dir) = tc.sessions_dir {
            match agent::session::Session::create(
                dir,
                &runtime.kind,
                runtime.model.as_deref().unwrap_or(""),
                tc.canon_root,
            ) {
                Ok(s) => *session = Some(s),
                Err(e) => println!("{}[warn]{} session create failed: {}", p.error, p.reset, term_safe(&e)),
            }
        }
    }

    let approve_col = p.secondary;
    let approve_rst = p.reset;
    let approve_fn = Box::new(move |what: &str| -> bool {
        eprint!("{approve_col}[approve]{approve_rst} {} [y/N]: ", term_safe(what));
        let _ = io::stderr().flush();
        let mut ans = String::new();
        if io::stdin().read_line(&mut ans).is_ok() {
            let t = ans.trim().to_ascii_lowercase();
            t == "y" || t == "yes"
        } else {
            false
        }
    });

    let mut ctx = match tools::Ctx::new(tc.canon_root, tools::Mode::WorkspaceWrite, tc.scratch.to_path_buf(), approve_fn) {
        Ok(c) => c,
        Err(e) => {
            println!("{}[error]{} {}", p.error, p.reset, term_safe(&e));
            return;
        }
    };
    ctx.set_policies(tc.perm, tc.access);
    let cp_dir = crate::data_dir(tc.cfg).join("checkpoints").join(tc.checkpoint_id);
    let cp_store = Rc::new(tools::checkpoint::CheckpointStore::new(cp_dir));
    cp_store.begin_turn();
    ctx.checkpoint = Some(Rc::clone(&cp_store));
    for r in tc.attached_roots.iter().skip(1) {
        let _ = ctx.add_root(r);
    }
    let is_local = engine::is_local_kind(&runtime.kind);
    let has_delegate = engine::has_distinct_delegate_role(
        tc.cfg,
        &runtime.provider_name,
        &runtime.kind,
        runtime.model.as_deref(),
    );
    let trace_cfg = agent::trace::TraceConfig::from_config(tc.cfg);
    let (trace_rec, trace_meta) = if trace_cfg.enabled {
        let run_id = session
            .as_ref()
            .map(|s| s.id.clone())
            .unwrap_or_else(|| tc.checkpoint_id.to_string());
        let meta = agent::trace::TraceMeta {
            provider: runtime.kind.clone(),
            model: runtime.model.clone().unwrap_or_default(),
            effort: Some(tc.effort.to_string()),
            parent_run_id: None,
        };
        let mut trace_secrets = ctx.secret_vars.clone();
        trace_secrets.extend(crate::custom_env_keys(tc.cfg));
        match agent::trace::TraceRecorder::new(
            &agent::trace::traces_dir(&crate::data_dir(tc.cfg)),
            &run_id,
            meta.clone(),
            trace_cfg.redact,
            trace_secrets,
        ) {
            Ok(rec) => {
                let rc = Rc::new(rec);
                let hook_rec = Rc::clone(&rc);
                ctx.decision_hook = Some(Box::new(move |tool, _what, outcome| {
                    hook_rec.push_decision(tool, outcome);
                }));
                (Some(rc), Some(meta))
            }
            Err(e) => {
                println!("{}[warn]{} trace init failed: {}", p.error, p.reset, term_safe(&e));
                (None, None)
            }
        }
    } else {
        (None, None)
    };
    let on_delegate_fallback: Option<Box<dyn Fn(&str, &str, &str)>> = trace_rec.as_ref().map(|tr| {
        let fb_rec = Rc::clone(tr);
        let fb_p = p;
        Box::new(move |from: &str, to: &str, reason: &str| {
            fb_rec.record_fallback(from, to, reason);
            eprintln!(
                "  {}│{} {}[fallback]{} {} -> {} ({})",
                fb_p.secondary,
                fb_p.reset,
                fb_p.muted,
                fb_p.reset,
                term_safe(from),
                term_safe(to),
                term_safe(reason)
            );
        }) as Box<dyn Fn(&str, &str, &str)>
    });
    crate::wire_ctx_handlers(
        &mut ctx,
        tc.cfg,
        tc.mem_cfg,
        !is_local,
        has_delegate,
        Some(Rc::clone(&tc.shared_local_engine)),
        on_delegate_fallback,
        tc.mcp_manager.cloned(),
    );

    let skills_cat = agent::skills::format_catalog(tc.discovered_skills, is_local);
    let mut tool_list = crate::build_tool_specs(
        tc.cfg,
        &runtime.provider_name,
        &runtime.kind,
        runtime.model.as_deref(),
    );
    tool_list.extend(crate::mcp_tool_specs(tc.mcp_manager));

    let hist_before = history.len();
    let mut prompt_msg = if images.is_empty() {
        Message::User(prompt_text.to_string())
    } else {
        Message::UserMultimodal {
            text: prompt_text.to_string(),
            images: images.to_vec(),
        }
    };
    history.push(prompt_msg.clone());

    let ws_exts_owned = crate::collect_workspace_exts(tc.canon_root);
    let ws_exts: Vec<&str> = ws_exts_owned.iter().map(String::as_str).collect();
    let tool_names: Vec<&str> = tool_list.iter().map(|t| t.name.as_str()).collect();
    let ponytail_level = if agent::ponytail::is_deactivation_command(prompt_text) {
        agent::ponytail::PonytailLevel::Off
    } else if let Some(raw) = tc.cfg.get("ponytail.level") {
        agent::ponytail::PonytailLevel::parse(raw).unwrap_or_else(|| agent::ponytail::resolve_default_level(tc.cfg))
    } else {
        agent::ponytail::resolve_default_level(tc.cfg)
    };
    let ponytail_view = match tc.cfg.get("ponytail.view").map(String::as_str) {
        Some("review") => agent::ponytail::PonytailView::Review,
        Some("audit") => agent::ponytail::PonytailView::Audit,
        _ => agent::ponytail::PonytailView::Active,
    };
    let hw_profile = crate::hardware::load_cached_hardware();
    let hw_env = hw_profile.as_ref().map(crate::hardware::format_prompt_envelope);
    let hw_ctx = hw_profile.as_ref().zip(hw_env.as_deref()).map(|(p, env)| {
        agent::prompts::HardwarePromptCtx {
            tier: p.tier.to_prompt_tier(),
            envelope: env,
        }
    });
    let assembled = agent::prompts::assemble_with_ponytail_and_hw(
        &agent::prompts::PromptContext {
            provider_kind: &runtime.kind,
            model: runtime.model.as_deref(),
            runtime: if is_local {
                agent::prompts::RuntimeProfile::Local
            } else {
                agent::prompts::RuntimeProfile::Cloud
            },
            user_prompt: prompt_text,
            workspace_exts: &ws_exts,
            tool_names: &tool_names,
            allow_diffusion: tools::media::diffusion_enabled(tc.cfg),
        },
        tc.heart,
        tc.mind_snap,
        tc.docs,
        tc.profile,
        &skills_cat,
        ponytail_level,
        ponytail_view,
        tc.reuse_map,
        hw_ctx.as_ref(),
    );

    if let Message::User(t) | Message::UserMultimodal { text: t, .. } = &mut prompt_msg {
        t.push_str(&assembled.guidance);
    }
    if let Some(last) = history.last_mut() {
        *last = prompt_msg.clone();
    }
    let cache = on_cfg(tc.cfg, "cache.enabled");

    let req = llm::ChatRequest {
        system: assembled.full_text,
        messages: history.clone(),
        tools: tool_list,
        max_tokens: tc.opts.max_tokens,
        effort: Some(tc.effort.to_string()),
        thinking: tc.thinking_on,
        cache,
    };

    let mut prompt_persisted = false;
    let mut save_err: Option<String> = None;
    let mut save = |m: &Message| {
        history.push(m.clone());
        if let (Some(s), None) = (session.as_mut(), &save_err) {
            if !prompt_persisted {
                if let Err(e) = s.append(&prompt_msg) {
                    save_err = Some(e);
                    return;
                }
                prompt_persisted = true;
            }
            save_err = s.append(m).err();
        }
    };

    let mut pending_skill_read: Option<String> = None;
    let mut on_event = |e: &agent::Event| match e {
        agent::Event::ToolCall { name, args } => {
            *session_tool_calls += 1;
            if name == "read" {
                pending_skill_read = pjson::parse(args)
                    .ok()
                    .and_then(|v| v.get("path").and_then(|x| x.as_str()).map(str::to_string))
                    .and_then(|p_str| extract_skill_name_from_path(&p_str, tc.canon_root));
            } else {
                pending_skill_read = None;
            }
            eprintln!(
                "  {}│{} {}[{}]{} {}",
                p.secondary,
                p.reset,
                p.muted,
                term_safe(name),
                p.reset,
                term_safe(&args.chars().take(160).collect::<String>())
            );
        }
        agent::Event::ToolResult { name, ok: true, .. } if name == "read" => {
            if let Some(skill_name) = pending_skill_read.take() {
                agent::learning::record_skill_use(&home::skills_dir(), &skill_name);
            }
        }
        agent::Event::ToolResult { .. } => {
            pending_skill_read = None;
        }
        agent::Event::Fallback { from, to, reason } => {
            eprintln!(
                "  {}│{} {}[fallback]{} {} -> {} ({})",
                p.secondary,
                p.reset,
                p.muted,
                p.reset,
                term_safe(from),
                term_safe(to),
                term_safe(reason)
            );
        }
        agent::Event::Usage { input, output, cached_input, cache_write, .. } => {
            usage_tracker.record(*input, *output, *cached_input, *cache_write);
        }
        agent::Event::Verify { state, checks } => {
            let passed = checks
                .iter()
                .filter(|c| !c.skipped && !c.timed_out && c.exit_code == Some(0))
                .count();
            let failed = checks
                .iter()
                .filter(|c| !c.skipped && (c.timed_out || c.exit_code != Some(0)))
                .count();
            let skipped = checks.iter().filter(|c| c.skipped).count();
            let col = match state.as_str() {
                "VERIFIED" => p.accent,
                "FAILED" => p.error,
                _ => p.secondary,
            };
            eprintln!(
                "  {}│{} {}[verify]{} {} (pass={} fail={} skip={})",
                p.secondary,
                p.reset,
                col,
                p.reset,
                term_safe(state),
                passed,
                failed,
                skipped
            );
        }
        agent::Event::Final(_) => {}
    };

    let mut verify_cfg = agent::verify::VerifyConfig::from_config(tc.cfg);
    verify_cfg.enabled |= tc.opts.verify;
    let run_opts = agent::RunOptions {
        verify: verify_cfg.enabled.then_some(verify_cfg),
        interactive_verify_approve: true,
        trace: trace_rec,
        trace_meta,
        prune_batch: agent::prune_batch(is_local, &runtime.kind, runtime.model.as_deref().unwrap_or(""), cache),
    };
    match agent::run_with_options(provider.as_ref(), &ctx, req, tc.opts.max_turns, &run_opts, &mut on_event, &mut save) {
        Ok(reply) => {
            println!("\n{}{}{}\n", p.text, term_safe(&reply), p.reset);
            if *session_tool_calls >= *next_compact_hint_at {
                println!(
                    "{}[hint]{} {} tool calls this session; consider /compact at a phase boundary (or /reflect first).",
                    p.muted, p.reset, *session_tool_calls
                );
                *next_compact_hint_at = *session_tool_calls + 25;
            }
        }
        Err(e) => {
            if history.len() == hist_before + 1 {
                history.truncate(hist_before);
            }
            println!("\n{}[error]{} {}\n", p.error, p.reset, term_safe(&e));
        }
    }
    if let Some(e) = save_err {
        eprintln!("{}[warn]{} session not fully saved: {}", p.muted, p.reset, term_safe(&e));
    }
}

pub fn run(opts: TuiOpts) -> Result<(), String> {
    platform_console::enable_vt_mode();
    let _ = home::ensure_layout();
    let mut cfg = crate::load_config();
    let get = |cfg: &BTreeMap<String, String>, k: &str| cfg.get(k).cloned();

    let (mut theme_name, mut p) = get(&cfg, "ui.theme")
        .as_deref()
        .and_then(theme::resolve_active_palette)
        .unwrap_or_else(|| ("peridot".to_string(), ThemeKind::Peridot.active_palette()));
    let mut no_blink = theme::reduced_motion(&cfg);
    let mut bottom_dock = !get(&cfg, "ui.input_position")
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("inline"));

    let has_split_policies = cfg.contains_key("defaults.permissions") || cfg.contains_key("defaults.access");
    let effective_mode = opts.mode.as_deref().or_else(|| {
        if has_split_policies {
            None
        } else {
            cfg.get("defaults.mode").map(String::as_str)
        }
    });
    let (mut perm, mut access) = match effective_mode {
        Some("read-only") => (tools::PermissionMode::Plan, tools::AccessLevel::Strict),
        Some("yolo") => (tools::PermissionMode::Auto, tools::AccessLevel::Full),
        _ => (
            get(&cfg, "defaults.permissions")
                .as_deref()
                .and_then(|s| s.parse().ok())
                .unwrap_or(tools::PermissionMode::AcceptEdits),
            get(&cfg, "defaults.access")
                .as_deref()
                .and_then(|s| s.parse().ok())
                .unwrap_or(tools::AccessLevel::Auto),
        ),
    };

    let root = opts
        .cd
        .clone()
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let canon_root = fs::canonicalize(&root).unwrap_or(root);

    if setup::is_stdin_tty() && !home::is_workspace_trusted(&canon_root) {
        if !setup::prompt_workspace_trust(&canon_root) {
            println!("Exited without trusting workspace.");
            return Ok(());
        }
        if let Err(e) = home::trust_workspace(&canon_root) {
            eprintln!("{}[warn]{} could not save workspace trust: {}", p.muted, p.reset, term_safe(&e));
        }
    }

    let mut attached_roots = vec![canon_root.clone()];
    for extra in crate::configured_extra_dirs(&cfg)
        .into_iter()
        .chain(opts.extra_dirs.iter().map(PathBuf::from))
    {
        if attached_roots.len() >= tools::MAX_WORKSPACES {
            break;
        }
        if let Ok(c) = fs::canonicalize(&extra) {
            if c.is_dir() && !attached_roots.contains(&c) {
                attached_roots.push(c);
            }
        }
    }

    let scratch = get(&cfg, "defaults.scratch_dir")
        .or_else(|| std::env::var("PERIDOT_CLI_SCRATCH").ok())
        .map(PathBuf::from)
        .unwrap_or_else(home::tmp_dir);

    let initial_provider = opts
        .provider
        .clone()
        .or_else(|| get(&cfg, "defaults.provider"))
        .unwrap_or_else(|| "llama-server".into());
    let mut runtime = prepare_runtime(&initial_provider, opts.model.clone(), opts.base_url.clone(), &cfg, &canon_root, p);
    let mut model_cache: BTreeMap<String, Vec<llm::models::ModelInfo>> = BTreeMap::new();
    let initial_effort = get(&cfg, "defaults.effort").unwrap_or_else(|| "medium".into());
    let (mut effort_profile, mut active_effort, mut thinking_on) =
        refresh_effort_state(&runtime, &cfg, &model_cache, &initial_effort);

    let load_skills = |cfg: &BTreeMap<String, String>| -> Vec<agent::skills::SkillMeta> {
        if on_cfg(cfg, "agent.skills") {
            crate::discover_skills(&canon_root, cfg)
        } else {
            Vec::new()
        }
    };
    let mut discovered_skills = load_skills(&cfg);
    let mut mem_cfg = crate::load_memory_config(&cfg);
    let mut docs = if on_cfg(&cfg, "agent.agents_md") {
        agent::project_docs_multi(&attached_roots)
    } else {
        String::new()
    };
    let mut heart = agent::learning::load_heart(Some(&home::prdt_home()));
    let mut mind_snap = agent::learning::PersonaStore::from_prdt_home(&home::prdt_home()).load_mind_snapshot();
    let mut profile = agent::user_profile(&canon_root, Some(&home::prdt_home()));

    let model_display = default_model_label(&runtime.kind, runtime.model.as_deref());
    let ready_notice = if let Some(ref err) = runtime.ready_err {
        Some((true, err.clone()))
    } else if !engine::is_local_kind(&runtime.kind) {
        Some((false, format!("{} ready · local_model armed", runtime.provider_name)))
    } else {
        None
    };

    let mut tip_engine = crate::tips::TipEngine::default();
    let startup_tip = tip_engine.maybe_tip(&cfg, "startup");
    let docked = bottom_dock && setup::is_stdin_tty() && !p.reset.is_empty();
    let mut gem_pos = print_banner(
        p,
        &theme_name,
        &runtime.provider_name,
        &model_display,
        perm,
        access,
        &active_effort,
        thinking_on,
        discovered_skills.len(),
        &attached_roots,
        ready_notice.as_ref().map(|(e, s)| (*e, s.as_str())),
        startup_tip.as_deref(),
        docked,
    );
    if no_blink || opts.resume.is_some() {
        gem_pos = None; // the resume notice scrolls the banner
    }

    let (term_w, term_h) = platform_console::terminal_size();
    let mut scroll_guard = ScrollRegionGuard::enter(docked, term_w, term_h, p);

    let shared_local_engine: Rc<RefCell<Option<engine::RunningEngine>>> = Rc::new(RefCell::new(None));
    let mut mcp_secret_vars: Vec<String> = tools::SECRET_VARS.iter().map(|s| s.to_string()).collect();
    mcp_secret_vars.extend(crate::custom_env_keys(&cfg));
    let mut mcp_manager = match crate::init_mcp_manager(&cfg, &canon_root, &mcp_secret_vars) {
        Ok(mgr) => mgr,
        Err(e) => {
            println!("{}[warn]{} mcp init failed: {}", p.error, p.reset, term_safe(&e));
            gem_pos = None;
            None
        }
    };
    let mut sessions_dir = on_cfg(&cfg, "sessions.enabled").then(|| crate::data_dir(&cfg).join("sessions"));
    let mut session: Option<agent::session::Session> = None;
    let mut history: Vec<Message> = Vec::new();
    let mut prompt_history: Vec<String> = Vec::new();
    let mut session_tool_calls: usize = 0;
    let mut next_compact_hint_at: usize = 30;
    let mut usage_tracker = UsageTracker::default();
    if let (Some(dir), Some(spec)) = (&sessions_dir, &opts.resume) {
        match agent::session::Session::open(dir, spec, &runtime.kind) {
            Ok((s, h)) => {
                println!("{}[session]{} resumed {} ({} messages)", p.muted, p.reset, s.id, h.len());
                session = Some(s);
                history = h;
            }
            Err(e) => println!("{}[warn]{} {}", p.error, p.reset, term_safe(&e)),
        }
    }
    let mut checkpoint_id = session
        .as_ref()
        .map(|s| s.id.clone())
        .unwrap_or_else(agent::session::mint_id);

    // Built once: a file added mid-session must not change the system prompt.
    let reuse_map = agent::ponytail::format_reuse_map(&canon_root, 2000);

    let mut blink_star = false;
    let mut paste_store = PasteStore::new();
    loop {
        let (_, cur_h) = platform_console::terminal_size();
        scroll_guard.sync(bottom_dock && setup::is_stdin_tty() && !p.reset.is_empty(), cur_h);
        let cur_model_label = default_model_label(&runtime.kind, runtime.model.as_deref());
        let mut dock = DockState {
            palette: p,
            bottom_dock,
            provider_name: &runtime.provider_name,
            model_label: &cur_model_label,
            effort: &active_effort,
            effort_levels: &effort_profile.levels,
            thinking_on,
            perm: &mut perm,
            access: &access,
            cfg: &cfg,
            model_cache: &mut model_cache,
        };
        let mut active_gem = if no_blink { None } else { gem_pos };
        let Some(raw_input) = read_interactive_input(&mut dock, &prompt_history, &mut active_gem, &mut blink_star, &mut paste_store)? else {
            break;
        };
        if !no_blink {
            gem_pos = active_gem;
        }
        if raw_input.is_empty() {
            continue;
        }
        if prompt_history.last().map(String::as_str) != Some(raw_input.as_str()) {
            prompt_history.push(raw_input.clone());
        }
        let input = raw_input;
        if is_exit_command(&input) {
            break;
        }

        if input.starts_with('/') && !input.starts_with("/memory ") && input != "/memory" {
            let mut parts = input.splitn(3, char::is_whitespace);
            let cmd = parts.next().unwrap_or("");
            let arg1 = parts.next().map(str::trim).filter(|s| !s.is_empty());
            let arg2 = parts.next().map(str::trim).filter(|s| !s.is_empty());
            let rest_all = input.strip_prefix(cmd).unwrap_or("").trim();

            match cmd {
                "/help" => print_tui_help(p),
                "/new" | "/clear" => {
                    history.clear();
                    session = None;
                    checkpoint_id = agent::session::mint_id();
                    session_tool_calls = 0;
                    next_compact_hint_at = 30;
                    usage_tracker.reset();
                    println!("{}[session]{} started fresh session", p.muted, p.reset);
                }
                "/undo" => {
                    let tokens: Vec<&str> = rest_all.split_whitespace().collect();
                    if tokens.is_empty() {
                        let removed = undo_last_exchange(&mut history);
                        session = None;
                        println!("{}[undo]{} removed {} message(s) ({} remaining)", p.muted, p.reset, removed, history.len());
                    } else if tokens == ["--changes"] {
                        let store = checkpoint_store_for(&cfg, &checkpoint_id);
                        let (removed, restore_res) = undo_with_changes(&mut history, &mut session, &store);
                        println!("{}[undo]{} removed {} message(s) ({} remaining)", p.muted, p.reset, removed, history.len());
                        match restore_res {
                            Ok(rep) => print_restore_report(&rep, p),
                            Err(e) => println!("{}[undo]{} {}", p.muted, p.reset, term_safe(&e)),
                        }
                    } else {
                        println!("{}usage: /undo [--changes]{}", p.muted, p.reset);
                    }
                }
                "/checkpoints" => {
                    let store = checkpoint_store_for(&cfg, &checkpoint_id);
                    match store.list() {
                        Ok(list) => {
                            if list.is_empty() {
                                println!("{}[checkpoints]{} none recorded for {}", p.muted, p.reset, checkpoint_id);
                            } else {
                                println!("{}Checkpoints ({}):{}", p.accent, checkpoint_id, p.reset);
                                for item in &list {
                                    let status = if item.restored { " [restored]" } else { "" };
                                    let files_str = if item.files.is_empty() {
                                        "(none)".to_string()
                                    } else {
                                        item.files.join(", ")
                                    };
                                    println!(
                                        "  {}  turn {}  {}  {} entry(s){}  {}",
                                        item.cp_id,
                                        item.turn,
                                        agent::session::utc(item.time),
                                        item.entry_count,
                                        status,
                                        term_safe(&files_str)
                                    );
                                }
                            }
                            println!("{}note: shell edits are not tracked in v0.1{}", p.muted, p.reset);
                        }
                        Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                    }
                }
                "/restore" => match parse_restore_args(rest_all, &canon_root) {
                    Ok((target, path_filter, force)) => {
                        let store = checkpoint_store_for(&cfg, &checkpoint_id);
                        match store.restore(&target, path_filter.as_deref(), force) {
                            Ok(rep) => print_restore_report(&rep, p),
                            Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                        }
                    }
                    Err(usage) => println!("{}{usage}{}", p.muted, p.reset),
                },
                "/diff" => {
                    let store = checkpoint_store_for(&cfg, &checkpoint_id);
                    match store.diff(arg1) {
                        Ok(diff_text) => println!("{}{}{}", p.text, term_safe(&diff_text), p.reset),
                        Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                    }
                }
                "/fork" => {
                    if let Some(ref dir) = sessions_dir {
                        match agent::session::Session::create(dir, &runtime.kind, runtime.model.as_deref().unwrap_or(""), &canon_root) {
                            Ok(mut forked) => {
                                for m in &history {
                                    let _ = forked.append(m);
                                }
                                println!("{}[fork]{} created session {} ({} messages)", p.accent, p.reset, forked.id, history.len());
                                session = Some(forked);
                            }
                            Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                        }
                    } else {
                        println!("{}[error]{} sessions are off", p.error, p.reset);
                    }
                }
                "/export" => {
                    let is_html = arg1 == Some("--html");
                    let dest_opt = if is_html { arg2 } else { arg1 };
                    let payload = if is_html {
                        paste::export_history_html(&history)
                    } else {
                        export_history_json(&history)
                    };
                    if let Some(dest) = dest_opt {
                        let out_path = canon_root.join(dest);
                        if !pmem::root::path_is_under(&out_path, &canon_root) {
                            println!("{}[error]{} export path must stay inside workspace", p.error, p.reset);
                        } else if let Err(e) = tools::write_atomic(&out_path, payload.as_bytes()) {
                            println!("{}[error]{} {e}", p.error, p.reset);
                        } else {
                            println!("{}[export]{} wrote {}", p.accent, p.reset, tools::show(&out_path));
                        }
                    } else {
                        println!("{payload}");
                    }
                }
                "/context" => {
                    let is_local = engine::is_local_kind(&runtime.kind);
                    let skills_cat = agent::skills::format_catalog(&discovered_skills, is_local);
                    let mut tool_list = crate::build_tool_specs(
                        &cfg,
                        &runtime.provider_name,
                        &runtime.kind,
                        runtime.model.as_deref(),
                    );
                    tool_list.extend(crate::mcp_tool_specs(mcp_manager.as_ref()));
                    let report = format_context_report(
                        arg1,
                        arg2,
                        &canon_root,
                        &mem_cfg,
                        is_local,
                        &heart,
                        &mind_snap,
                        &docs,
                        &profile,
                        &discovered_skills,
                        &skills_cat,
                        &tool_list,
                        &history,
                        &usage_tracker,
                        opts.max_tokens,
                        agent::prune_batch(is_local, &runtime.kind, runtime.model.as_deref().unwrap_or(""), on_cfg(&cfg, "cache.enabled")),
                    );
                    println!("{}{}{}", p.text, term_safe(&report), p.reset);
                }
                "/compact" => {
                    if history.len() <= 2 {
                        println!("{}[compact]{} history already short ({} messages)", p.muted, p.reset, history.len());
                    } else {
                        let split = safe_compact_split(&history, 2);
                        let cloud_enabled = on_cfg(&cfg, "cloud.enabled");
                        let has_valid_summarizer = llm::router::RouterConfig::from_config(&cfg)
                            .roles
                            .get("summarizer")
                            .is_some_and(|t| engine::is_target_valid_and_allowed(&cfg, t, cloud_enabled));
                        if has_valid_summarizer || runtime.provider.is_some() {
                            if split == 0 {
                                println!("{}[compact]{} nothing older to summarize cleanly yet", p.muted, p.reset);
                            } else {
                                let older = export_history_json(&history[..split]);
                                let req = llm::ChatRequest {
                                    system: "Summarize the conversation below concisely for continuing work. Preserve file paths, decisions, and open tasks.".into(),
                                    messages: vec![Message::User(older)],
                                    tools: Vec::new(),
                                    max_tokens: 4096,
                                    effort: Some("fast".into()),
                                    thinking: false,
                                    cache: false,
                                };
                                let mut on_fb = |from: &str, to: &str, reason: &str| {
                                    eprintln!(
                                        "  {}│{} {}[fallback]{} {} -> {} ({})",
                                        p.secondary,
                                        p.reset,
                                        p.muted,
                                        p.reset,
                                        term_safe(from),
                                        term_safe(to),
                                        term_safe(reason)
                                    );
                                };
                                if let Some(res) = engine::compact_with_summarizer_role(
                                    &cfg,
                                    &canon_root,
                                    cloud_enabled,
                                    &shared_local_engine,
                                    &req,
                                    &mut on_fb,
                                ) {
                                    match res.and_then(|(resp, used)| apply_compaction(&mut history, split, &resp).map(|()| used)) {
                                        Ok(used) => {
                                            session = None;
                                            println!(
                                                "{}[compact]{} compressed earlier turns via {} (kept {} messages)",
                                                p.accent,
                                                p.reset,
                                                term_safe(&used.label()),
                                                history.len()
                                            );
                                        }
                                        Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                                    }
                                } else if let Some(ref provider) = runtime.provider {
                                    let done = provider.chat(&req).map_err(|e| e.to_string()).and_then(|resp| apply_compaction(&mut history, split, &resp));
                                    match done {
                                        Ok(()) => {
                                            session = None;
                                            println!("{}[compact]{} compressed earlier turns (kept {} messages)", p.accent, p.reset, history.len());
                                        }
                                        Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                                    }
                                }
                            }
                        } else {
                            let split = safe_compact_split(&history, 4);
                            if split > 0 {
                                let keep = history.split_off(split);
                                history = keep;
                                session = None;
                            }
                            println!("{}[compact]{} trimmed to last {} messages (offline)", p.muted, p.reset, history.len());
                        }
                    }
                }
                "/btw" => {
                    if rest_all.is_empty() {
                        println!("{}usage: /btw <question>{}", p.muted, p.reset);
                    } else if let Some(ref provider) = runtime.provider {
                        let mut msgs = history.clone();
                        msgs.push(Message::User(rest_all.to_string()));
                        let req = llm::ChatRequest {
                            system: "Answer this side question concisely without calling tools.".into(),
                            messages: msgs,
                            tools: Vec::new(),
                            max_tokens: 1024,
                            effort: Some("fast".into()),
                            thinking: false,
                            cache: false,
                        };
                        match provider.chat(&req) {
                            Ok(resp) => println!("\n{}{}{}\n", p.text, term_safe(&resp.text), p.reset),
                            Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e.to_string())),
                        }
                    } else {
                        println!("{}[error]{} {}", p.error, p.reset, term_safe(runtime.ready_err.as_deref().unwrap_or("provider unavailable")));
                    }
                }
                "/wire" => match arg1 {
                    Some("on") | Some("enable") => {
                        cfg.insert("wire.enabled".into(), "true".into());
                        let _ = home::write_config(&cfg);
                        println!("{}[wire]{} enabled (active when [cloud] enabled != false)", p.accent, p.reset);
                    }
                    Some("off") | Some("disable") => {
                        cfg.insert("wire.enabled".into(), "false".into());
                        let _ = home::write_config(&cfg);
                        println!("{}[wire]{} disabled", p.muted, p.reset);
                    }
                    _ => {
                        let on = tools::wire::wire_enabled(&cfg);
                        let mode = tools::wire::wire_mode(&cfg);
                        println!("{}[wire]{} enabled={on} mode={mode} (/wire on|off)", p.accent, p.reset);
                    }
                },
                "/theme" => match arg1 {
                    Some("custom") => match theme::prompt_custom_theme() {
                        Ok((ct, pal, path)) => {
                            theme_name = ct.name;
                            p = pal;
                            persist_theme(&mut cfg, &theme_name, p);
                            println!("{}[theme]{} saved to {}", p.muted, p.reset, path.display());
                        }
                        Err(e) => println!("{}[theme]{} {}", p.error, p.reset, term_safe(&e)),
                    },
                    Some(name) => match theme::resolve_active_palette(name) {
                        Some((resolved, pal)) => {
                            theme_name = resolved;
                            p = pal;
                            persist_theme(&mut cfg, &theme_name, p);
                        }
                        None => println!("{}unknown theme '{name}' (use: peridot | uncoalesced | obsidian | amber | phosphor | sandy-shores | custom){}", p.error, p.reset),
                    },
                    None => {
                        let choices = setup::theme_choices(&theme_name);
                        let def_i = choices.iter().position(|c| c.id == theme_name).unwrap_or(0);
                        if let Some(idx) = setup::pick_one("Select terminal theme:", &choices, def_i) {
                            let picked = &choices[idx].id;
                            if picked == "+custom" {
                                if let Ok((ct, pal, path)) = theme::prompt_custom_theme() {
                                    theme_name = ct.name;
                                    p = pal;
                                    persist_theme(&mut cfg, &theme_name, p);
                                    println!("{}[theme]{} saved to {}", p.muted, p.reset, path.display());
                                }
                            } else if let Some((resolved, pal)) = theme::resolve_active_palette(picked) {
                                theme_name = resolved;
                                p = pal;
                                persist_theme(&mut cfg, &theme_name, p);
                            }
                        }
                    }
                },
                "/workspace" | "/ws" => match arg1 {
                    None | Some("list") => {
                        println!("{}Workspaces ({}/{}):{}", p.accent, attached_roots.len(), tools::MAX_WORKSPACES, p.reset);
                        for (i, r) in attached_roots.iter().enumerate() {
                            let tag = if i == 0 { "primary" } else { "extra" };
                            println!("  [{}] {} ({})", i + 1, tools::show(r), tag);
                        }
                    }
                    Some("add") => {
                        let dir_str = input.splitn(3, char::is_whitespace).nth(2).map(str::trim).unwrap_or("");
                        if dir_str.is_empty() {
                            println!("{}usage: /workspace add <dir>{}", p.muted, p.reset);
                        } else if attached_roots.len() >= tools::MAX_WORKSPACES {
                            println!("{}[error]{} workspace limit reached ({})", p.error, p.reset, tools::MAX_WORKSPACES);
                        } else {
                            match fs::canonicalize(dir_str) {
                                Ok(c) if c.is_dir() => {
                                    if setup::is_stdin_tty() && !home::is_workspace_trusted(&c) {
                                        if !setup::prompt_workspace_trust(&c) {
                                            println!("{}[workspace]{} skipped untrusted folder {}", p.muted, p.reset, tools::show(&c));
                                            continue;
                                        }
                                        let _ = home::trust_workspace(&c);
                                    }
                                    if !attached_roots.contains(&c) {
                                        attached_roots.push(c.clone());
                                        let _ = persist_extra_workspaces(&mut cfg, &attached_roots);
                                        docs = if on_cfg(&cfg, "agent.agents_md") { agent::project_docs_multi(&attached_roots) } else { String::new() };
                                    }
                                    println!("{}[workspace]{} attached {} (total={})", p.accent, p.reset, tools::show(&c), attached_roots.len());
                                }
                                Ok(c) => println!("{}[error]{} {} is not a directory", p.error, p.reset, tools::show(&c)),
                                Err(e) => println!("{}[error]{} {dir_str}: {e}", p.error, p.reset),
                            }
                        }
                    }
                    Some("remove") => {
                        let target = input.splitn(3, char::is_whitespace).nth(2).map(str::trim).unwrap_or("");
                        if target.is_empty() {
                            println!("{}usage: /workspace remove <dir|index>{}", p.muted, p.reset);
                        } else if let Ok(idx) = target.parse::<usize>() {
                            if idx >= 2 && idx <= attached_roots.len() {
                                let removed = attached_roots.remove(idx - 1);
                                let _ = persist_extra_workspaces(&mut cfg, &attached_roots);
                                docs = if on_cfg(&cfg, "agent.agents_md") { agent::project_docs_multi(&attached_roots) } else { String::new() };
                                println!("{}[workspace]{} detached {}", p.accent, p.reset, tools::show(&removed));
                            } else {
                                println!("{}[error]{} invalid extra workspace index (use 2..={})", p.error, p.reset, attached_roots.len());
                            }
                        } else {
                            let canon = fs::canonicalize(target).unwrap_or_else(|_| PathBuf::from(target));
                            let before = attached_roots.len();
                            if attached_roots[0] == canon {
                                println!("{}[error]{} cannot remove primary workspace", p.error, p.reset);
                            } else {
                                attached_roots.retain(|r| r != &canon && tools::show(r) != target);
                                if attached_roots.len() < before {
                                    let _ = persist_extra_workspaces(&mut cfg, &attached_roots);
                                    docs = if on_cfg(&cfg, "agent.agents_md") { agent::project_docs_multi(&attached_roots) } else { String::new() };
                                    println!("{}[workspace]{} detached {target}", p.accent, p.reset);
                                } else {
                                    println!("{}[error]{} workspace '{target}' not found", p.error, p.reset);
                                }
                            }
                        }
                    }
                    _ => println!("{}usage: /workspace [list | add <dir> | remove <dir|index>]{}", p.muted, p.reset),
                },
                "/permissions" => match arg1.map(str::parse::<tools::PermissionMode>) {
                    Some(Ok(pm)) => {
                        perm = pm;
                        cfg.remove("defaults.mode");
                        cfg.insert("defaults.permissions".into(), pm.as_str().into());
                        let _ = home::write_config(&cfg);
                        println!("{}[permissions]{} {} - {}", p.accent, p.reset, pm.as_str(), pm.description());
                    }
                    Some(Err(e)) => println!("{}[error]{} {e}", p.error, p.reset),
                    None => {
                        println!("{}[permissions]{} active: {} (access: {})", p.accent, p.reset, perm.as_str(), access.as_str());
                        for pm in [tools::PermissionMode::Auto, tools::PermissionMode::Manual, tools::PermissionMode::AcceptEdits, tools::PermissionMode::Plan] {
                            let mark = if pm == perm { "*" } else { " " };
                            println!("  {mark} {:<13} {}", pm.as_str(), pm.description());
                        }
                    }
                },
                "/access" => match arg1.map(str::parse::<tools::AccessLevel>) {
                    Some(Ok(ax)) => {
                        access = ax;
                        cfg.remove("defaults.mode");
                        cfg.insert("defaults.access".into(), ax.as_str().into());
                        let _ = home::write_config(&cfg);
                        println!("{}[access]{} {} - {}", p.accent, p.reset, ax.as_str(), ax.description());
                    }
                    Some(Err(e)) => println!("{}[error]{} {e}", p.error, p.reset),
                    None => {
                        println!("{}[access]{} active: {} (permissions: {})", p.accent, p.reset, access.as_str(), perm.as_str());
                        for ax in [tools::AccessLevel::Strict, tools::AccessLevel::Auto, tools::AccessLevel::Full] {
                            let mark = if ax == access { "*" } else { " " };
                            println!("  {mark} {:<10} {}", ax.as_str(), ax.description());
                        }
                    }
                },
                "/effort" => match arg1 {
                    Some(lvl) => {
                        let norm = lvl.trim().to_ascii_lowercase();
                        if effort_profile.levels.iter().any(|l| l == &norm) {
                            active_effort = norm.clone();
                            thinking_on = llm::effort::thinking_enabled(&active_effort, effort_profile.supports_thinking);
                            cfg.insert("defaults.effort".into(), active_effort.clone());
                            let _ = home::write_config(&cfg);
                            println!(
                                "{}[effort]{} {} (thinking={})",
                                p.accent,
                                p.reset,
                                active_effort,
                                if thinking_on { "ON" } else { "OFF" }
                            );
                        } else {
                            println!(
                                "{}[error]{} unsupported effort '{}' for {} (valid: {})",
                                p.error,
                                p.reset,
                                norm,
                                default_model_label(&runtime.kind, runtime.model.as_deref()),
                                effort_profile.levels.join(" | ")
                            );
                        }
                    }
                    None => {
                        println!(
                            "{}[effort]{} active={} (thinking={}) for {}",
                            p.accent,
                            p.reset,
                            active_effort,
                            if thinking_on { "ON" } else { "OFF" },
                            default_model_label(&runtime.kind, runtime.model.as_deref())
                        );
                        println!("  valid levels: {}", effort_profile.levels.join(" | "));
                    }
                },
                "/mode" => match arg1.map(str::parse::<tools::Mode>) {
                    Some(Ok(m)) => {
                        let (pm, ax) = match m {
                            tools::Mode::ReadOnly => (tools::PermissionMode::Plan, tools::AccessLevel::Strict),
                            tools::Mode::WorkspaceWrite => (tools::PermissionMode::AcceptEdits, tools::AccessLevel::Auto),
                            tools::Mode::Yolo => (tools::PermissionMode::Auto, tools::AccessLevel::Full),
                        };
                        perm = pm;
                        access = ax;
                        println!("{}[mode]{} {:?} (permissions={}, access={})", p.accent, p.reset, m, perm.as_str(), access.as_str());
                    }
                    Some(Err(e)) => println!("{}[error]{} {e}", p.error, p.reset),
                    None => println!("{}[mode]{} permissions={} access={} (use /permissions or /access)", p.muted, p.reset, perm.as_str(), access.as_str()),
                },
                "/provider" => match arg1 {
                    Some(name) => {
                        let old_kind = runtime.kind.clone();
                        runtime = prepare_runtime(name, None, None, &cfg, &canon_root, p);
                        if old_kind != runtime.kind {
                            sanitize_history_on_provider_switch(&mut history, &old_kind, &runtime.kind);
                            session = None;
                        }
                        let _ = fetch_or_cached_models(&runtime.provider_name, &cfg, &mut model_cache);
                        let (ep, eff, th) = refresh_effort_state(&runtime, &cfg, &model_cache, &active_effort);
                        effort_profile = ep;
                        active_effort = eff;
                        thinking_on = th;
                        if let Some(ref e) = runtime.ready_err {
                            println!("{}[error]{} {}", p.error, p.reset, term_safe(e));
                        } else {
                            println!(
                                "{}[provider]{} {} (model={}, effort={}, thinking={})",
                                p.accent,
                                p.reset,
                                runtime.provider_name,
                                default_model_label(&runtime.kind, runtime.model.as_deref()),
                                active_effort,
                                if thinking_on { "ON" } else { "OFF" }
                            );
                        }
                    }
                    None => println!("{}usage: /provider <llama-server|strata-poly|nim|anthropic|openai|gemini|NAME>{}", p.muted, p.reset),
                },
                "/model" => match arg1 {
                    Some("fav") => match arg2 {
                        Some(entry) => match add_favorite(&mut cfg, entry) {
                            Ok(favs) => println!("{}[model]{} favorites ({}/3): {}", p.accent, p.reset, favs.len(), favs.join(", ")),
                            Err(e) => println!("{}[error]{} {}", p.error, p.reset, e),
                        },
                        None => {
                            let favs = parse_favorites(&cfg);
                            println!("{}[model]{} favorites ({}/3): {}", p.muted, p.reset, favs.len(), if favs.is_empty() { "(none)".into() } else { favs.join(", ") });
                        }
                    },
                    Some("unfav") => match arg2 {
                        Some(entry) => match remove_favorite(&mut cfg, entry) {
                            Ok(favs) => println!("{}[model]{} favorites ({}/3): {}", p.accent, p.reset, favs.len(), if favs.is_empty() { "(none)".into() } else { favs.join(", ") }),
                            Err(e) => println!("{}[error]{} {}", p.error, p.reset, e),
                        },
                        None => println!("{}usage: /model unfav <provider:model>{}", p.muted, p.reset),
                    },
                    Some(arg) => {
                        let (new_prov, new_model) = if let Some(m2) = arg2 {
                            (resolve_model_shortcut(arg, &runtime.provider_name, &cfg).0, Some(m2.to_string()))
                        } else {
                            resolve_model_shortcut(arg, &runtime.provider_name, &cfg)
                        };
                        let old_kind = runtime.kind.clone();
                        runtime = prepare_runtime(&new_prov, new_model, None, &cfg, &canon_root, p);
                        if old_kind != runtime.kind {
                            sanitize_history_on_provider_switch(&mut history, &old_kind, &runtime.kind);
                            session = None;
                        }
                        let _ = fetch_or_cached_models(&runtime.provider_name, &cfg, &mut model_cache);
                        let (ep, eff, th) = refresh_effort_state(&runtime, &cfg, &model_cache, &active_effort);
                        effort_profile = ep;
                        active_effort = eff;
                        thinking_on = th;
                        if let Some(ref e) = runtime.ready_err {
                            println!("{}[error]{} {}", p.error, p.reset, term_safe(e));
                        } else {
                            println!(
                                "{}[model]{} provider={} model={} effort={} thinking={}",
                                p.accent,
                                p.reset,
                                runtime.provider_name,
                                default_model_label(&runtime.kind, runtime.model.as_deref()),
                                active_effort,
                                if thinking_on { "ON" } else { "OFF" }
                            );
                        }
                    }
                    None => match interactive_model_menu(&runtime, &cfg, &mut model_cache) {
                        Ok(Some((prov, mdl))) => {
                            let old_kind = runtime.kind.clone();
                            runtime = prepare_runtime(&prov, mdl, None, &cfg, &canon_root, p);
                            if old_kind != runtime.kind {
                                sanitize_history_on_provider_switch(&mut history, &old_kind, &runtime.kind);
                                session = None;
                            }
                            let (ep, eff, th) = refresh_effort_state(&runtime, &cfg, &model_cache, &active_effort);
                            effort_profile = ep;
                            active_effort = eff;
                            thinking_on = th;
                            if let Some(ref e) = runtime.ready_err {
                                println!("{}[error]{} {}", p.error, p.reset, term_safe(e));
                            } else {
                                println!(
                                    "{}[model]{} provider={} model={} effort={} thinking={}",
                                    p.accent,
                                    p.reset,
                                    runtime.provider_name,
                                    default_model_label(&runtime.kind, runtime.model.as_deref()),
                                    active_effort,
                                    if thinking_on { "ON" } else { "OFF" }
                                );
                            }
                        }
                        Ok(None) => println!("{}[model]{} cancelled", p.muted, p.reset),
                        Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                    },
                },
                "/onboarding" => {
                    if let Err(e) = setup::run_onboarding(&canon_root) {
                        println!("{}[error]{} {}", p.error, p.reset, term_safe(&e));
                    } else {
                        cfg = crate::load_config();
                        if let Some((resolved, pal)) = get(&cfg, "ui.theme").as_deref().and_then(theme::resolve_active_palette) {
                            theme_name = resolved;
                            p = pal;
                        }
                    }
                }
                "/tips" | "/tip" => match arg1 {
                    Some("off") | Some("disable") => {
                        crate::tips::set_tips_enabled(&mut cfg, false);
                        let _ = home::write_config(&cfg);
                        println!("{}[tips]{} disabled (re-enable anytime with /tip on)", p.muted, p.reset);
                    }
                    Some("on") | Some("enable") => {
                        crate::tips::set_tips_enabled(&mut cfg, true);
                        let _ = home::write_config(&cfg);
                        println!("{}[tips]{} enabled. {}", p.accent, p.reset, crate::tips::OPT_OUT_FOOTER);
                    }
                    Some("list") | Some("all") => {
                        println!("{}{}{}", p.muted, crate::tips::TipEngine::format_all(), p.reset);
                    }
                    _ => {
                        let on = crate::tips::tips_enabled(&cfg);
                        println!("{}[tips]{} enabled={on}. {}", p.accent, p.reset, crate::tips::OPT_OUT_FOOTER);
                    }
                },
                "/setup" | "/connect" => {
                    let sec = if cmd == "/connect" { Some("model") } else { arg1 };
                    if let Err(e) = setup::run_wizard(sec, &canon_root) {
                        println!("{}[error]{} {}", p.error, p.reset, term_safe(&e));
                    } else {
                        cfg = crate::load_config();
                        let np = get(&cfg, "defaults.provider").unwrap_or_else(|| runtime.provider_name.clone());
                        let nm = get(&cfg, "defaults.model");
                        if let Some((resolved, pal)) = get(&cfg, "ui.theme").as_deref().and_then(theme::resolve_active_palette) {
                            theme_name = resolved;
                            p = pal;
                        }
                        no_blink = theme::reduced_motion(&cfg);
                        bottom_dock = !get(&cfg, "ui.input_position")
                            .as_deref()
                            .is_some_and(|v| v.eq_ignore_ascii_case("inline"));
                        let old_kind = runtime.kind.clone();
                        runtime = prepare_runtime(&np, nm, None, &cfg, &canon_root, p);
                        if old_kind != runtime.kind {
                            sanitize_history_on_provider_switch(&mut history, &old_kind, &runtime.kind);
                            session = None;
                        }
                        let (ep, eff, th) = refresh_effort_state(&runtime, &cfg, &model_cache, &active_effort);
                        effort_profile = ep;
                        active_effort = eff;
                        thinking_on = th;
                        discovered_skills = load_skills(&cfg);
                        heart = agent::learning::load_heart(Some(&home::prdt_home()));
                        mind_snap = agent::learning::PersonaStore::from_prdt_home(&home::prdt_home()).load_mind_snapshot();
                        profile = agent::user_profile(&canon_root, Some(&home::prdt_home()));
                    }
                }
                "/doctor" => {
                    if let Err(e) = setup::run_doctor(&canon_root) {
                        println!("{}[error]{} {}", p.error, p.reset, term_safe(&e));
                    }
                }
                "/reload" => {
                    cfg = crate::load_config();
                    no_blink = theme::reduced_motion(&cfg);
                    bottom_dock = !get(&cfg, "ui.input_position")
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case("inline"));
                    if let Some((resolved, pal)) = theme::resolve_active_palette(&theme_name) {
                        theme_name = resolved;
                        p = pal;
                    }
                    mem_cfg = crate::load_memory_config(&cfg);
                    docs = if on_cfg(&cfg, "agent.agents_md") { agent::project_docs_multi(&attached_roots) } else { String::new() };
                    heart = agent::learning::load_heart(Some(&home::prdt_home()));
                    mind_snap = agent::learning::PersonaStore::from_prdt_home(&home::prdt_home()).load_mind_snapshot();
                    profile = agent::user_profile(&canon_root, Some(&home::prdt_home()));
                    discovered_skills = load_skills(&cfg);
                    sessions_dir = on_cfg(&cfg, "sessions.enabled").then(|| crate::data_dir(&cfg).join("sessions"));
                    drop(mcp_manager);
                    let mut mcp_secret_vars: Vec<String> = tools::SECRET_VARS.iter().map(|s| s.to_string()).collect();
                    mcp_secret_vars.extend(crate::custom_env_keys(&cfg));
                    mcp_manager = match crate::init_mcp_manager(&cfg, &canon_root, &mcp_secret_vars) {
                        Ok(mgr) => mgr,
                        Err(e) => {
                            println!("{}[warn]{} mcp reload failed: {}", p.error, p.reset, term_safe(&e));
                            None
                        }
                    };
                    let (ep, eff, th) = refresh_effort_state(&runtime, &cfg, &model_cache, &active_effort);
                    effort_profile = ep;
                    active_effort = eff;
                    thinking_on = th;
                    println!(
                        "{}[reload]{} config, HEART.md, MIND.md, AGENTS.md, USER.md ({} bytes), skills ({}), workspaces ({})",
                        p.accent,
                        p.reset,
                        profile.len(),
                        discovered_skills.len(),
                        attached_roots.len()
                    );
                }
                "/init" => {
                    match pmem::init(&canon_root, &crate::data_dir(&cfg), &mem_cfg, true, None) {
                        Ok(out) => println!("{}{}{}", p.text, term_safe(&out), p.reset),
                        Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                    }
                    let ws_profile = canon_root.join("USER.md");
                    if !ws_profile.exists() {
                        match tools::write_atomic(&ws_profile, b"# User Profile\n\n- Keep edits concise and verified.\n") {
                            Ok(()) => println!("{}[init]{} created {}", p.accent, p.reset, tools::show(&ws_profile)),
                            Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                        }
                    }
                }
                "/review" => {
                    let diff_stat = Command::new("git")
                        .args(["diff", "--stat"])
                        .current_dir(&canon_root)
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                        .unwrap_or_default();
                    let review_prompt = if diff_stat.trim().is_empty() {
                        "Review the current repository for correctness bugs, security boundaries, and unnecessary bloat.".to_string()
                    } else {
                        format!("Review these uncommitted changes for bugs, security issues, and bloat:\n{diff_stat}")
                    };
                    let tc = TurnCtx {
                        canon_root: &canon_root,
                        scratch: &scratch,
                        opts: &opts,
                        shared_local_engine: Rc::clone(&shared_local_engine),
                        cfg: &cfg,
                        mem_cfg: &mem_cfg,
                        discovered_skills: &discovered_skills,
                        heart: &heart,
                        mind_snap: &mind_snap,
                        reuse_map: &reuse_map,
                        docs: &docs,
                        profile: &profile,
                        perm,
                        access,
                        effort: &active_effort,
                        thinking_on,
                        attached_roots: &attached_roots,
                        sessions_dir: sessions_dir.as_ref(),
                        checkpoint_id: &checkpoint_id,
                        mcp_manager: mcp_manager.as_ref(),
                        palette: p,
                    };
                    execute_agent_turn(&review_prompt, &tc, &mut runtime, &mut history, &mut session, &mut session_tool_calls, &mut next_compact_hint_at, &mut usage_tracker);
                    if cfg!(not(windows)) {
                        gem_pos = None;
                    }
                }
                "/learn" => {
                    let lp = agent::learning::build_learn_prompt(rest_all);
                    let tc = TurnCtx {
                        canon_root: &canon_root,
                        scratch: &scratch,
                        opts: &opts,
                        shared_local_engine: Rc::clone(&shared_local_engine),
                        cfg: &cfg,
                        mem_cfg: &mem_cfg,
                        discovered_skills: &discovered_skills,
                        heart: &heart,
                        mind_snap: &mind_snap,
                        reuse_map: &reuse_map,
                        docs: &docs,
                        profile: &profile,
                        perm,
                        access,
                        effort: &active_effort,
                        thinking_on,
                        attached_roots: &attached_roots,
                        sessions_dir: sessions_dir.as_ref(),
                        checkpoint_id: &checkpoint_id,
                        mcp_manager: mcp_manager.as_ref(),
                        palette: p,
                    };
                    execute_agent_turn(&lp, &tc, &mut runtime, &mut history, &mut session, &mut session_tool_calls, &mut next_compact_hint_at, &mut usage_tracker);
                    discovered_skills = load_skills(&cfg);
                    if cfg!(not(windows)) {
                        gem_pos = None;
                    }
                }
                "/reflect" => {
                    let rp = agent::learning::build_reflect_prompt();
                    let tc = TurnCtx {
                        canon_root: &canon_root,
                        scratch: &scratch,
                        opts: &opts,
                        shared_local_engine: Rc::clone(&shared_local_engine),
                        cfg: &cfg,
                        mem_cfg: &mem_cfg,
                        discovered_skills: &discovered_skills,
                        heart: &heart,
                        mind_snap: &mind_snap,
                        reuse_map: &reuse_map,
                        docs: &docs,
                        profile: &profile,
                        perm,
                        access,
                        effort: &active_effort,
                        thinking_on,
                        attached_roots: &attached_roots,
                        sessions_dir: sessions_dir.as_ref(),
                        checkpoint_id: &checkpoint_id,
                        mcp_manager: mcp_manager.as_ref(),
                        palette: p,
                    };
                    execute_agent_turn(&rp, &tc, &mut runtime, &mut history, &mut session, &mut session_tool_calls, &mut next_compact_hint_at, &mut usage_tracker);
                    mind_snap = agent::learning::PersonaStore::from_prdt_home(&home::prdt_home()).load_mind_snapshot();
                    discovered_skills = load_skills(&cfg);
                    if cfg!(not(windows)) {
                        gem_pos = None;
                    }
                }
                "/evolve" => {
                    let store = agent::learning::PersonaStore::from_prdt_home(&home::prdt_home());
                    let ep = agent::learning::build_evolve_prompt(&store);
                    let tc = TurnCtx {
                        canon_root: &canon_root,
                        scratch: &scratch,
                        opts: &opts,
                        shared_local_engine: Rc::clone(&shared_local_engine),
                        cfg: &cfg,
                        mem_cfg: &mem_cfg,
                        discovered_skills: &discovered_skills,
                        heart: &heart,
                        mind_snap: &mind_snap,
                        reuse_map: &reuse_map,
                        docs: &docs,
                        profile: &profile,
                        perm,
                        access,
                        effort: &active_effort,
                        thinking_on,
                        attached_roots: &attached_roots,
                        sessions_dir: sessions_dir.as_ref(),
                        checkpoint_id: &checkpoint_id,
                        mcp_manager: mcp_manager.as_ref(),
                        palette: p,
                    };
                    execute_agent_turn(&ep, &tc, &mut runtime, &mut history, &mut session, &mut session_tool_calls, &mut next_compact_hint_at, &mut usage_tracker);
                    discovered_skills = load_skills(&cfg);
                    if cfg!(not(windows)) {
                        gem_pos = None;
                    }
                }
                "/skills" => {
                    if arg1 == Some("install") {
                        if let Some(repo) = arg2 {
                            match setup::install_skills_from_github(repo, &home::skills_dir()) {
                                Ok(names) => {
                                    println!("{}[installed]{} {}", p.accent, p.reset, names.join(", "));
                                    discovered_skills = load_skills(&cfg);
                                }
                                Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                            }
                        } else {
                            println!("{}usage: /skills install <owner/repo | https://github.com/...>{}", p.muted, p.reset);
                        }
                    } else if arg1 == Some("pin") {
                        if let Some(name) = arg2 {
                            match agent::learning::pin_skill(&home::skills_dir(), name, true) {
                                Ok(()) => {
                                    println!("{}[skills]{} pinned '{name}'", p.accent, p.reset);
                                    discovered_skills = load_skills(&cfg);
                                }
                                Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                            }
                        } else {
                            println!("{}usage: /skills pin <name>{}", p.muted, p.reset);
                        }
                    } else if arg1 == Some("unarchive") {
                        if let Some(name) = arg2 {
                            match agent::learning::unarchive_skill(&home::skills_dir(), name) {
                                Ok(()) => {
                                    println!("{}[skills]{} restored '{name}'", p.accent, p.reset);
                                    discovered_skills = load_skills(&cfg);
                                }
                                Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                            }
                        } else {
                            println!("{}usage: /skills unarchive <name>{}", p.muted, p.reset);
                        }
                    } else if discovered_skills.is_empty() {
                        println!("{}no skills found in skills/ or {}{}", p.muted, tools::show(&home::skills_dir()), p.reset);
                    } else {
                        for s in &discovered_skills {
                            println!("  {}•{} {}{}{} [{}] - {}", p.accent, p.reset, p.secondary, s.name, p.reset, s.targets, s.description);
                        }
                    }
                }
                "/sessions" => match crate::list_sessions_text(&cfg) {
                    Ok(txt) => println!("{txt}"),
                    Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                },
                "/ponytail" => match arg1.map(|s| s.to_ascii_lowercase()).as_deref() {
                    None | Some("status") => {
                        let lvl = cfg
                            .get("ponytail.level")
                            .and_then(|s| agent::ponytail::PonytailLevel::parse(s))
                            .unwrap_or_else(|| agent::ponytail::resolve_default_level(&cfg));
                        let view = cfg.get("ponytail.view").map(String::as_str).unwrap_or("active");
                        println!("{}[ponytail]{} level={} view={}", p.accent, p.reset, lvl.as_str(), view);
                    }
                    Some("review") => {
                        cfg.insert("ponytail.view".into(), "review".into());
                        println!("{}[ponytail]{} view=review (read-only checklist active)", p.accent, p.reset);
                    }
                    Some("audit") => {
                        cfg.insert("ponytail.view".into(), "audit".into());
                        println!("{}[ponytail]{} view=audit (repo audit checklist active)", p.accent, p.reset);
                    }
                    Some(raw) => match agent::ponytail::PonytailLevel::parse(raw) {
                        Some(lvl) => {
                            cfg.insert("ponytail.level".into(), lvl.as_str().into());
                            cfg.insert("ponytail.view".into(), "active".into());
                            println!("{}[ponytail]{} level={} view=active", p.accent, p.reset, lvl.as_str());
                        }
                        None => println!("{}usage: /ponytail [off|lite|full|ultra|review|audit]{}", p.muted, p.reset),
                    },
                },
                "/debt" => {
                    let markers = tools::debt::scan_debt(&canon_root);
                    println!("{}{}{}", p.text, term_safe(&tools::debt::format_debt_report(&markers)), p.reset);
                }
                "/projects" => {
                    let ptxt = crate::data_dir(&cfg).join("projects.txt");
                    let prune = arg1 == Some("prune");
                    match crate::projects_list_and_prune(&ptxt, prune) {
                        Ok((rows, removed)) if prune => {
                            println!("{}[projects]{} pruned {removed} missing project(s); {} remaining", p.accent, p.reset, rows.len());
                        }
                        Ok((rows, _)) if rows.is_empty() => {
                            println!("{}no registered projects yet{}", p.muted, p.reset);
                        }
                        Ok((rows, _)) => {
                            for (id, path_str) in rows {
                                let state = if Path::new(&path_str).exists() { "ok" } else { "missing" };
                                println!("  {id} [{state}] {}", term_safe(&path_str));
                            }
                        }
                        Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
                    }
                }
                _ => println!("{}unknown command '{cmd}' (try /help){}", p.error, p.reset),
            }
            continue;
        }

        if input == "/memory" || input.starts_with("/memory ") {
            let target = input.strip_prefix("/memory").unwrap_or("").trim();
            if !mem_cfg.enabled {
                println!("{}[error]{} memory is off: [memory] enabled = false", p.error, p.reset);
                continue;
            }
            let res = if target.is_empty() {
                pmem::recall(&canon_root, &mem_cfg, None, None, None, None, None, false)
            } else {
                pmem::focus(&canon_root, &mem_cfg, target, None, false)
            };
            match res {
                Ok(out) => println!("{}{}{}", p.text, term_safe(&out), p.reset),
                Err(e) => println!("{}[error]{} {}", p.error, p.reset, term_safe(&e)),
            }
            continue;
        }

        let tc = TurnCtx {
            canon_root: &canon_root,
            scratch: &scratch,
            opts: &opts,
            shared_local_engine: Rc::clone(&shared_local_engine),
            cfg: &cfg,
            mem_cfg: &mem_cfg,
            discovered_skills: &discovered_skills,
            heart: &heart,
            mind_snap: &mind_snap,
            reuse_map: &reuse_map,
            docs: &docs,
            profile: &profile,
            perm,
            access,
            effort: &active_effort,
            thinking_on,
            attached_roots: &attached_roots,
            sessions_dir: sessions_dir.as_ref(),
            checkpoint_id: &checkpoint_id,
            mcp_manager: mcp_manager.as_ref(),
            palette: p,
        };
        let (expanded_input, pasted_images) = paste_store.expand(&input);
        paste_store.clear();
        execute_agent_turn_with_images(&expanded_input, &pasted_images, &tc, &mut runtime, &mut history, &mut session, &mut session_tool_calls, &mut next_compact_hint_at, &mut usage_tracker);
        if let Some(msg) = tip_engine.maybe_tip(&cfg, "turn") {
            println!("{}{msg}{}", p.muted, p.reset);
        }
        if cfg!(not(windows)) {
            gem_pos = None;
        }
    }

    if let Some(s) = &session {
        println!("{}session {} (resume with --resume {}){}", p.muted, s.id, s.id, p.reset);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_fits_its_width_gate_and_letters_line_up() {
        let rows = banner_rows(Palette::plain());
        let widths: Vec<usize> = rows.iter().map(|r| r.chars().count()).collect();
        assert_eq!(widths[1], widths[2]);
        assert_eq!(widths[2], widths[3]);
        // 2 columns of left margin, and the last column stays free so nothing auto-wraps.
        assert!(widths.iter().all(|w| w + 2 < BANNER_COLS as usize), "{widths:?}");
    }

    #[test]
    fn screen_rows_counts_wraps_and_newlines_but_not_colour() {
        assert_eq!(screen_rows("", 10), 1);
        assert_eq!(screen_rows("0123456789", 10), 1);
        assert_eq!(screen_rows("0123456789a", 10), 2);
        assert_eq!(screen_rows("a\n0123456789a", 10), 3);
        assert_eq!(screen_rows("\x1b[38;2;1;2;3m0123456789\x1b[0m", 10), 1);
    }

    #[test]
    fn model_shortcut_switches_provider_and_model_prefixes() {
        let mut cfg = BTreeMap::new();
        cfg.insert("providers.myproxy.kind".into(), "openai".into());

        assert_eq!(resolve_model_shortcut("nim", "llama-server", &cfg), ("nim".into(), None));
        assert_eq!(resolve_model_shortcut("local", "nim", &cfg), ("llama-server".into(), None));
        assert_eq!(resolve_model_shortcut("myproxy", "llama-server", &cfg), ("myproxy".into(), None));
        assert_eq!(
            resolve_model_shortcut("nim:nvidia/nemotron-3.5-super-vl-120b-a12b", "llama-server", &cfg),
            ("nim".into(), Some("nvidia/nemotron-3.5-super-vl-120b-a12b".into()))
        );
        assert_eq!(
            resolve_model_shortcut("nvidia/nemotron-3.5-lightning-30b-a3b", "llama-server", &cfg),
            ("nim".into(), Some("nvidia/nemotron-3.5-lightning-30b-a3b".into()))
        );
        assert_eq!(
            resolve_model_shortcut("claude-opus-5-5", "nim", &cfg),
            ("anthropic".into(), Some("claude-opus-5-5".into()))
        );
        assert_eq!(
            resolve_model_shortcut("custom-local-qwen", "llama-server", &cfg),
            ("llama-server".into(), Some("custom-local-qwen".into()))
        );
    }

    #[test]
    fn model_root_items_order_default_local_favorites_and_providers() {
        let mut cfg = BTreeMap::new();
        cfg.insert("defaults.provider".into(), "gemini".into());
        cfg.insert("model.favorites".into(), "anthropic:claude-opus-5-5;nim:nvidia/nemotron-3.5-lightning-30b-a3b;openai:o3".into());
        let items = ordered_model_root_items(&cfg);
        assert_eq!(items[0].label, "gemini");
        assert_eq!(items[1].label, "local");
        assert!(items[2].label.starts_with("* anthropic:"));
        assert!(items[3].label.starts_with("* nim:"));
        assert!(items[4].label.starts_with("* openai:"));
        assert!(items.iter().any(|it| it.label == "llama-server"));
    }

    #[test]
    fn popup_filter_and_exit_command_work() {
        let all = filter_commands("/");
        assert_eq!(all.len(), SLASH_COMMANDS.len());

        let mo = filter_commands("/mo");
        assert!(mo.iter().any(|c| c.name == "/model"));
        assert!(mo.iter().any(|c| c.name == "/mode"));
        assert!(filter_commands("/eff").iter().any(|c| c.name == "/effort"));
        assert!(filter_commands("/perm").iter().any(|c| c.name == "/permissions"));
        assert!(filter_commands("/acc").iter().any(|c| c.name == "/access"));

        assert!(is_exit_command("exit"));
        assert!(is_exit_command("QUIT"));
        assert!(is_exit_command("/exit"));
        assert!(is_exit_command("/quit"));
        assert!(!is_exit_command("hello"));
    }

    #[test]
    fn line_editor_ctrl_a_word_and_cursor_edits() {
        let mut ed = LineEditor::default();
        ed.insert_str("hello world");
        assert_eq!(ed.as_string(), "hello world");
        assert_eq!(ed.cursor, 11);

        ed.move_word_left();
        assert_eq!(ed.cursor, 6);
        assert!(ed.delete_word_back());
        assert_eq!(ed.as_string(), "world");

        ed.move_home();
        ed.insert_str("hi ");
        assert_eq!(ed.as_string(), "hi world");
        ed.move_end();
        assert_eq!(ed.cursor, 8);

        ed.select_all();
        assert!(ed.selected_all);
        ed.insert_char('x');
        assert_eq!(ed.as_string(), "x");
        assert!(!ed.selected_all);

        ed.insert_str("abc def");
        ed.move_left();
        ed.move_left();
        assert!(ed.clear_to_end());
        assert_eq!(ed.as_string(), "xabc d");
        assert!(ed.clear_to_start());
        assert_eq!(ed.as_string(), "");
    }

    #[test]
    fn undo_compact_provider_switch_and_skill_path_helpers() {
        let mut h = vec![
            Message::User("q1".into()),
            Message::Assistant {
                text: "a1".into(),
                tool_calls: vec![llm::ToolCall { id: "t1".into(), name: "read".into(), args: pjson::Value::Null }],
                raw: Some(pjson::Value::Str("raw".into())),
            },
            Message::ToolResults(vec![llm::ToolResult { id: "t1".into(), name: "read".into(), content: "ok".into(), is_error: false }]),
            Message::Assistant { text: "done".into(), tool_calls: vec![], raw: Some(pjson::Value::Str("raw2".into())) },
        ];
        // Compaction must keep the User message + ToolUse + ToolResults together instead of splitting mid-turn.
        assert_eq!(safe_compact_split(&h, 2), 0);

        sanitize_history_on_provider_switch(&mut h, "anthropic", "gemini");
        assert!(h.iter().all(|m| !matches!(m, Message::Assistant { raw: Some(_), .. })));

        // Backslash paths only parse as paths on Windows.
        #[cfg(windows)]
        assert_eq!(
            extract_skill_name_from_path(r"E:\Peridot CLI\skills\pmem-recall\SKILL.md", Path::new(r"E:\Other")),
            Some("pmem-recall".into())
        );
        assert_eq!(
            extract_skill_name_from_path("skills/pmem-recall/SKILL.md", Path::new(r"E:\Peridot CLI")),
            Some("pmem-recall".into())
        );
        assert_eq!(extract_skill_name_from_path("src/main.rs", Path::new(r"E:\Peridot CLI")), None);

        assert_eq!(undo_last_exchange(&mut h), 4);
        assert!(h.is_empty());

        let mut c = vec![
            Message::User("first question".into()),
            Message::Assistant { text: "first answer".into(), tool_calls: vec![], raw: None },
            Message::User("second question".into()),
            Message::Assistant { text: "second answer".into(), tool_calls: vec![], raw: None },
        ];
        let split = safe_compact_split(&c, 2);
        assert_eq!(split, 2);
        let reply = |text: &str, stop| llm::ChatResponse { text: text.into(), tool_calls: vec![], stop, raw: None, usage: None };
        let before = c.clone();
        assert!(apply_compaction(&mut c, split, &reply(" \n", llm::Stop::End)).is_err());
        assert!(apply_compaction(&mut c, split, &reply("half a summ", llm::Stop::MaxTokens)).is_err());
        assert_eq!(c, before, "a bad summary must not replace the history");
        apply_compaction(&mut c, split, &reply("summary of first turn", llm::Stop::End)).unwrap();
        assert!(matches!(&c[0], Message::User(s) if s.contains("summary of first turn")));
        assert!(matches!(&c[1], Message::Assistant { .. }), "compaction must insert Assistant ack before User tail");
        assert!(matches!(&c[2], Message::User(s) if s == "second question"));
    }

    #[test]
    fn checkpoint_slash_commands_and_undo_with_changes() {
        assert!(filter_commands("/ch").iter().any(|c| c.name == "/checkpoints"));
        assert!(filter_commands("/res").iter().any(|c| c.name == "/restore"));
        assert!(filter_commands("/di").iter().any(|c| c.name == "/diff"));

        let base = tools::test_scratch_dir("tui-cp-cmd");
        let _ = fs::remove_dir_all(&base);
        let ws = base.join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("note.txt"), "before\n").unwrap();

        let (t1, p1, f1) = parse_restore_args("last", &ws).unwrap();
        assert_eq!(t1, "last");
        assert!(p1.is_none());
        assert!(!f1);

        let (t2, p2, f2) = parse_restore_args("cp-0001 note.txt --force", &ws).unwrap();
        assert_eq!(t2, "cp-0001");
        assert!(p2.unwrap().ends_with("note.txt"));
        assert!(f2);

        let store = tools::checkpoint::CheckpointStore::new(base.join("cp"));
        let mut ctx = tools::Ctx::new(&ws, tools::Mode::WorkspaceWrite, base.join("scratch"), Box::new(|_| true)).unwrap();
        let rc_store = Rc::new(store);
        ctx.checkpoint = Some(Rc::clone(&rc_store));
        rc_store.begin_turn();
        tools::run(&ctx, "edit", &pjson::parse(r#"{"path":"note.txt","old_text":"before","new_text":"after"}"#).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(ws.join("note.txt")).unwrap(), "after\n");

        // /undo --changes with empty history still restores latest checkpoint
        let mut h = Vec::new();
        let mut s = None;
        let (removed, rep) = undo_with_changes(&mut h, &mut s, &rc_store);
        assert_eq!(removed, 0);
        assert_eq!(rep.unwrap().cp_id, "cp-0001");
        assert_eq!(fs::read_to_string(ws.join("note.txt")).unwrap(), "before\n");
    }

    #[test]
    fn context_command_reports_estimated_sections_and_exact_usage() {
        assert!(filter_commands("/con").iter().any(|c| c.name == "/context"));
        let base = tools::test_scratch_dir("tui-context-cmd");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let mut tracker = UsageTracker::default();
        tracker.record(512, 64, Some(128), None);
        let rep = format_context_report(
            None,
            None,
            &base,
            &pmem::MemoryConfig::default(),
            true,
            "Heart",
            "Mind",
            "Docs",
            "Profile",
            &[],
            "- s: d",
            &agent::tool_specs(false),
            &[Message::User("hi".into())],
            &tracker,
            4096,
            1,
        );
        assert!(rep.contains("est. (bytes/3.8)"), "{rep}");
        assert!(rep.contains("tools_schema"), "{rep}");
        assert!(rep.contains("exact usage (last turn): input=512, output=64, cached=128"), "{rep}");
    }
}
