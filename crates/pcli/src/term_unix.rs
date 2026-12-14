// Engineered by uncoalesced
//! Cross-platform POSIX terminal input, raw mode, safe DSR/DEC banner blink, and clipboard support.
//! Supports Linux (glibc & musl across x86_64/aarch64/arm/x86/riscv64), macOS, and Android/Termux
//! with zero crates.io dependencies.

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnixKey {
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
}

/// Decode one key event from a raw terminal byte slice; returns `(key, bytes_consumed)`.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn decode_key_bytes(buf: &[u8]) -> Option<(UnixKey, usize)> {
    if buf.is_empty() {
        return None;
    }
    match buf[0] {
        1 => Some((UnixKey::CtrlA, 1)),
        3 => Some((UnixKey::CtrlC, 1)),
        4 => Some((UnixKey::CtrlD, 1)),
        8 | 0x7f => Some((UnixKey::Backspace, 1)),
        9 => Some((UnixKey::Tab, 1)),
        10 | 13 => Some((UnixKey::Enter, 1)),
        11 => Some((UnixKey::CtrlK, 1)),
        12 => Some((UnixKey::CtrlL, 1)),
        21 => Some((UnixKey::CtrlU, 1)),
        22 => Some((UnixKey::CtrlV, 1)),
        23 => Some((UnixKey::CtrlW, 1)),
        24 => Some((UnixKey::CtrlX, 1)),
        0x1b => {
            if buf.len() == 1 {
                return Some((UnixKey::Esc, 1));
            }
            // macOS Option+Left / Option+Right (Meta-b / Meta-f)
            if buf[1] == b'b' {
                return Some((UnixKey::WordLeft, 2));
            }
            if buf[1] == b'f' {
                return Some((UnixKey::WordRight, 2));
            }
            if buf[1] == b'O' && buf.len() >= 3 {
                return match buf[2] {
                    b'A' => Some((UnixKey::Up, 3)),
                    b'B' => Some((UnixKey::Down, 3)),
                    b'C' => Some((UnixKey::Right, 3)),
                    b'D' => Some((UnixKey::Left, 3)),
                    b'H' => Some((UnixKey::Home, 3)),
                    b'F' => Some((UnixKey::End, 3)),
                    _ => Some((UnixKey::Esc, 1)),
                };
            }
            if buf[1] == b'[' {
                // Bracketed paste start/end markers: skip sequence cleanly so paste text flows through.
                if buf.starts_with(b"\x1b[200~") || buf.starts_with(b"\x1b[201~") {
                    return decode_key_bytes(&buf[6..]).map(|(k, n)| (k, n + 6));
                }
                if buf.len() >= 3 {
                    match buf[2] {
                        b'A' => return Some((UnixKey::Up, 3)),
                        b'B' => return Some((UnixKey::Down, 3)),
                        b'C' => return Some((UnixKey::Right, 3)),
                        b'D' => return Some((UnixKey::Left, 3)),
                        b'H' => return Some((UnixKey::Home, 3)),
                        b'F' => return Some((UnixKey::End, 3)),
                        b'Z' => return Some((UnixKey::ShiftTab, 3)),
                        _ => {}
                    }
                }
                // Extended CSI sequences terminated by ASCII letter or '~'
                if let Some(rel_end) = buf[2..]
                    .iter()
                    .position(|&b| b == b'~' || b.is_ascii_alphabetic())
                {
                    let end = 2 + rel_end;
                    let body = &buf[2..=end];
                    let key = match body {
                        b"1~" | b"7~" => Some(UnixKey::Home),
                        b"4~" | b"8~" => Some(UnixKey::End),
                        b"3~" => Some(UnixKey::Delete),
                        b"1;5D" | b"5D" | b"1;3D" => Some(UnixKey::WordLeft),
                        b"1;5C" | b"5C" | b"1;3C" => Some(UnixKey::WordRight),
                        b"1;5H" => Some(UnixKey::Home),
                        b"1;5F" => Some(UnixKey::End),
                        _ => None,
                    };
                    if let Some(k) = key {
                        return Some((k, end + 1));
                    }
                    return Some((UnixKey::Esc, end + 1));
                }
            }
            Some((UnixKey::Esc, 1))
        }
        b if b < 32 => Some((UnixKey::Esc, 1)),
        b => {
            let width = if b < 0x80 {
                1
            } else if (b & 0xE0) == 0xC0 {
                2
            } else if (b & 0xF0) == 0xE0 {
                3
            } else if (b & 0xF8) == 0xF0 {
                4
            } else {
                return Some((UnixKey::Esc, 1));
            };
            if buf.len() < width {
                return None;
            }
            if let Ok(s) = std::str::from_utf8(&buf[..width]) {
                if let Some(ch) = s.chars().next() {
                    return Some((UnixKey::Char(ch), width));
                }
            }
            Some((UnixKey::Esc, 1))
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::io::{self, Write};
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    static YANK_CLIPBOARD: Mutex<Option<String>> = Mutex::new(None);

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    const POLLIN: i16 = 0x0001;
    const STDIN_FD: i32 = 0;
    const STDOUT_FD: i32 = 1;

    #[repr(C)]
    struct WinSize {
        ws_row: u16,
        ws_col: u16,
        ws_xpixel: u16,
        ws_ypixel: u16,
    }

    #[cfg(target_os = "android")]
    type IoctlReq = i32;
    #[cfg(not(target_os = "android"))]
    type IoctlReq = std::ffi::c_ulong;

    #[cfg(target_os = "macos")]
    const TIOCGWINSZ: IoctlReq = 0x4008_7468;
    #[cfg(not(target_os = "macos"))]
    const TIOCGWINSZ: IoctlReq = 0x5413;

    extern "C" {
        fn isatty(fd: i32) -> i32;
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
        fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
        fn ioctl(fd: i32, request: IoctlReq, ...) -> i32;
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn terminal_size() -> (u16, u16) {
        let mut ws = WinSize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
        let rc = unsafe { ioctl(STDOUT_FD, TIOCGWINSZ, &mut ws) };
        if rc == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
            (ws.ws_col, ws.ws_row)
        } else {
            (80, 24)
        }
    }

    #[cfg(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android"
    ))]
    mod tty_abi {
        pub type TcFlag = u32;
        pub const TCSANOW: i32 = 0;
        pub const ISIG: TcFlag = 0x0001;
        pub const ICANON: TcFlag = 0x0002;
        pub const ECHO: TcFlag = 0x0008;
        pub const IEXTEN: TcFlag = 0x8000;
        pub const ICRNL: TcFlag = 0x0100;
        pub const IXON: TcFlag = 0x0400;
        pub const VTIME: usize = 5;
        pub const VMIN: usize = 6;

        #[repr(C)]
        #[derive(Clone, Copy)]
        pub struct Termios {
            pub c_iflag: TcFlag,
            pub c_oflag: TcFlag,
            pub c_cflag: TcFlag,
            pub c_lflag: TcFlag,
            pub c_line: u8,
            #[cfg(target_os = "android")]
            pub c_cc: [u8; 19],
            #[cfg(not(target_os = "android"))]
            pub c_cc: [u8; 32],
            #[cfg(not(target_os = "android"))]
            pub c_ispeed: u32,
            #[cfg(not(target_os = "android"))]
            pub c_ospeed: u32,
        }

        extern "C" {
            pub fn tcgetattr(fd: i32, termios: *mut Termios) -> i32;
            pub fn tcsetattr(fd: i32, optional_actions: i32, termios: *const Termios) -> i32;
        }
    }

    #[cfg(target_os = "macos")]
    mod tty_abi {
        pub type TcFlag = u64;
        pub const TCSANOW: i32 = 0;
        pub const ECHO: TcFlag = 0x0000_0008;
        pub const ISIG: TcFlag = 0x0000_0080;
        pub const ICANON: TcFlag = 0x0000_0100;
        pub const IEXTEN: TcFlag = 0x0000_0400;
        pub const ICRNL: TcFlag = 0x0000_0100;
        pub const IXON: TcFlag = 0x0000_0200;
        pub const VMIN: usize = 16;
        pub const VTIME: usize = 17;

        #[repr(C)]
        #[derive(Clone, Copy)]
        pub struct Termios {
            pub c_iflag: TcFlag,
            pub c_oflag: TcFlag,
            pub c_cflag: TcFlag,
            pub c_lflag: TcFlag,
            pub c_cc: [u8; 20],
            pub c_ispeed: u64,
            pub c_ospeed: u64,
        }

        extern "C" {
            pub fn tcgetattr(fd: i32, termios: *mut Termios) -> i32;
            pub fn tcsetattr(fd: i32, optional_actions: i32, termios: *const Termios) -> i32;
        }
    }

    #[cfg(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android",
        target_os = "macos"
    ))]
    pub fn has_native_termios() -> bool {
        true
    }

    #[cfg(not(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android",
        target_os = "macos"
    )))]
    pub fn has_native_termios() -> bool {
        false
    }

    pub fn is_stdin_tty() -> bool {
        has_native_termios() && unsafe { isatty(STDIN_FD) != 0 }
    }

    #[cfg(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android",
        target_os = "macos"
    ))]
    pub struct RawModeGuard {
        orig: tty_abi::Termios,
    }

    #[cfg(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android",
        target_os = "macos"
    ))]
    impl RawModeGuard {
        pub fn enter() -> Option<Self> {
            unsafe {
                let mut orig = std::mem::zeroed::<tty_abi::Termios>();
                if tty_abi::tcgetattr(STDIN_FD, &mut orig) != 0 {
                    return None;
                }
                let mut raw = orig;
                raw.c_iflag &= !(tty_abi::ICRNL | tty_abi::IXON);
                raw.c_lflag &= !(tty_abi::ICANON | tty_abi::ECHO | tty_abi::ISIG | tty_abi::IEXTEN);
                raw.c_cc[tty_abi::VMIN] = 1;
                raw.c_cc[tty_abi::VTIME] = 0;
                if tty_abi::tcsetattr(STDIN_FD, tty_abi::TCSANOW, &raw) != 0 {
                    return None;
                }
                Some(Self { orig })
            }
        }
    }

    #[cfg(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android",
        target_os = "macos"
    ))]
    impl Drop for RawModeGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = tty_abi::tcsetattr(STDIN_FD, tty_abi::TCSANOW, &self.orig);
            }
        }
    }

    #[cfg(not(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android",
        target_os = "macos"
    )))]
    pub struct RawModeGuard;

    #[cfg(not(any(
        all(
            target_os = "linux",
            any(
                target_arch = "x86_64",
                target_arch = "aarch64",
                target_arch = "arm",
                target_arch = "x86",
                target_arch = "riscv64"
            )
        ),
        target_os = "android",
        target_os = "macos"
    )))]
    impl RawModeGuard {
        pub fn enter() -> Option<Self> {
            None
        }
    }

    pub fn read_secret_line() -> io::Result<String> {
        #[cfg(any(
            all(
                target_os = "linux",
                any(
                    target_arch = "x86_64",
                    target_arch = "aarch64",
                    target_arch = "arm",
                    target_arch = "x86",
                    target_arch = "riscv64"
                )
            ),
            target_os = "android",
            target_os = "macos"
        ))]
        {
            struct EchoGuard {
                orig: tty_abi::Termios,
                active: bool,
            }
            impl Drop for EchoGuard {
                fn drop(&mut self) {
                    if self.active {
                        unsafe {
                            let _ = tty_abi::tcsetattr(STDIN_FD, tty_abi::TCSANOW, &self.orig);
                        }
                    }
                }
            }
            let mut guard = EchoGuard {
                orig: unsafe { std::mem::zeroed() },
                active: false,
            };
            if is_stdin_tty() && unsafe { tty_abi::tcgetattr(STDIN_FD, &mut guard.orig) == 0 } {
                let mut no_echo = guard.orig;
                no_echo.c_lflag &= !tty_abi::ECHO;
                if unsafe { tty_abi::tcsetattr(STDIN_FD, tty_abi::TCSANOW, &no_echo) == 0 } {
                    guard.active = true;
                }
            }
            let mut buf = String::new();
            let res = io::stdin().read_line(&mut buf);
            drop(guard);
            println!();
            return res.map(|_| buf.trim().to_string());
        }
        #[cfg(not(any(
            all(
                target_os = "linux",
                any(
                    target_arch = "x86_64",
                    target_arch = "aarch64",
                    target_arch = "arm",
                    target_arch = "x86",
                    target_arch = "riscv64"
                )
            ),
            target_os = "android",
            target_os = "macos"
        )))]
        {
            let tty = unsafe { isatty(STDIN_FD) != 0 };
            if tty {
                let _ = Command::new("stty").arg("-echo").status();
            }
            let mut buf = String::new();
            let res = io::stdin().read_line(&mut buf);
            if tty {
                let _ = Command::new("stty").arg("echo").status();
                println!();
            }
            res.map(|_| buf.trim().to_string())
        }
    }

    /// Wait for readable input on stdin. `timeout_ms = None` waits indefinitely (`poll` timeout -1).
    pub fn wait_for_input(timeout_ms: Option<i32>) -> bool {
        let mut pfd = PollFd {
            fd: STDIN_FD,
            events: POLLIN,
            revents: 0,
        };
        let to = timeout_ms.unwrap_or(-1);
        let rc = unsafe { poll(&mut pfd, 1, to) };
        rc > 0 && (pfd.revents & POLLIN) != 0
    }

    pub fn read_key_raw() -> Option<UnixKey> {
        let mut buf = [0u8; 32];
        let n = unsafe { read(STDIN_FD, buf.as_mut_ptr().cast(), 1) };
        if n <= 0 {
            return None;
        }
        let mut len = 1usize;
        if buf[0] == 0x1b {
            while len < buf.len() && wait_for_input(Some(25)) {
                let k = unsafe { read(STDIN_FD, buf.as_mut_ptr().add(len).cast(), 1) };
                if k <= 0 {
                    break;
                }
                len += 1;
                if let Some((key, used)) = decode_key_bytes(&buf[..len]) {
                    if used == len && key != UnixKey::Esc {
                        return Some(key);
                    }
                    if buf[1] == b'[' && (buf[len - 1] == b'~' || buf[len - 1].is_ascii_alphabetic()) {
                        return Some(key);
                    }
                }
            }
        } else if buf[0] >= 0x80 {
            let need = if (buf[0] & 0xE0) == 0xC0 {
                2
            } else if (buf[0] & 0xF0) == 0xE0 {
                3
            } else {
                4
            };
            while len < need && wait_for_input(Some(25)) {
                let k = unsafe { read(STDIN_FD, buf.as_mut_ptr().add(len).cast(), 1) };
                if k <= 0 {
                    break;
                }
                len += 1;
            }
        }
        decode_key_bytes(&buf[..len]).map(|(k, _)| k)
    }

    /// Query 1-based `(row, col)` cursor position via DSR (`\x1b[6n`) with an 80ms timeout.
    pub fn query_cursor_pos() -> Option<(u16, u16)> {
        let _guard = RawModeGuard::enter()?;
        print!("\x1b[6n");
        let _ = io::stdout().flush();
        let mut resp = Vec::new();
        while resp.len() < 32 && wait_for_input(Some(80)) {
            let mut b = 0u8;
            let n = unsafe { read(STDIN_FD, (&mut b as *mut u8).cast(), 1) };
            if n <= 0 {
                break;
            }
            resp.push(b);
            if b == b'R' {
                break;
            }
        }
        let s = std::str::from_utf8(&resp).ok()?;
        let inner = s.strip_prefix("\x1b[")?.strip_suffix('R')?;
        let (r, c) = inner.split_once(';')?;
        Some((r.parse().ok()?, c.parse().ok()?))
    }

    pub fn write_gem_core_char(pos: (u16, u16), blink_star: bool, color: &str, reset: &str) {
        let ch = if blink_star { '*' } else { '●' };
        print!("\x1b7\x1b[{};{}H{color}{ch}{reset}\x1b8", pos.0, pos.1);
        let _ = io::stdout().flush();
    }

    fn pipe_into(cmd: &str, args: &[&str], text: &str) -> bool {
        let Ok(mut child) = Command::new(cmd)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        child.wait().is_ok_and(|s| s.success())
    }

    fn read_from(cmd: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(cmd)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            None
        }
    }

    pub fn set_clipboard_text(text: &str) -> bool {
        if let Ok(mut g) = YANK_CLIPBOARD.lock() {
            *g = Some(text.to_string());
        }
        #[cfg(target_os = "macos")]
        if pipe_into("pbcopy", &[], text) {
            return true;
        }
        #[cfg(target_os = "android")]
        if pipe_into("termux-clipboard-set", &[], text) {
            return true;
        }
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
        {
            if std::env::var_os("TERMUX_VERSION").is_some() && pipe_into("termux-clipboard-set", &[], text) {
                return true;
            }
            if std::env::var_os("WAYLAND_DISPLAY").is_some() && pipe_into("wl-copy", &[], text) {
                return true;
            }
            if pipe_into("xclip", &["-selection", "clipboard"], text) {
                return true;
            }
            if pipe_into("xsel", &["--clipboard", "--input"], text) {
                return true;
            }
        }
        true // retained in YANK_CLIPBOARD fallback for headless/SSH terminals
    }

    pub fn get_clipboard_text() -> Option<String> {
        #[cfg(target_os = "macos")]
        if let Some(s) = read_from("pbpaste", &[]) {
            return Some(s);
        }
        #[cfg(target_os = "android")]
        if let Some(s) = read_from("termux-clipboard-get", &[]) {
            return Some(s);
        }
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
        {
            if std::env::var_os("TERMUX_VERSION").is_some() {
                if let Some(s) = read_from("termux-clipboard-get", &[]) {
                    return Some(s);
                }
            }
            if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                if let Some(s) = read_from("wl-paste", &["--no-newline"]) {
                    return Some(s);
                }
            }
            if let Some(s) = read_from("xclip", &["-o", "-selection", "clipboard"]) {
                return Some(s);
            }
            if let Some(s) = read_from("xsel", &["--clipboard", "--output"]) {
                return Some(s);
            }
        }
        YANK_CLIPBOARD.lock().ok().and_then(|g| g.clone())
    }
}

#[cfg(unix)]
pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_control_csi_ss3_option_and_utf8() {
        assert_eq!(decode_key_bytes(&[1]), Some((UnixKey::CtrlA, 1)));
        assert_eq!(decode_key_bytes(&[3]), Some((UnixKey::CtrlC, 1)));
        assert_eq!(decode_key_bytes(&[22]), Some((UnixKey::CtrlV, 1)));
        assert_eq!(decode_key_bytes(b"\x1b[A"), Some((UnixKey::Up, 3)));
        assert_eq!(decode_key_bytes(b"\x1bOB"), Some((UnixKey::Down, 3)));
        assert_eq!(decode_key_bytes(b"\x1b[Z"), Some((UnixKey::ShiftTab, 3)));
        assert_eq!(decode_key_bytes(b"\x1b[3~"), Some((UnixKey::Delete, 4)));
        assert_eq!(decode_key_bytes(b"\x1b[1;5D"), Some((UnixKey::WordLeft, 6)));
        assert_eq!(decode_key_bytes(b"\x1bb"), Some((UnixKey::WordLeft, 2)));
        assert_eq!(decode_key_bytes(b"\x1bf"), Some((UnixKey::WordRight, 2)));
        assert_eq!(decode_key_bytes(b"\x1b[200~a"), Some((UnixKey::Char('a'), 7)));
        assert_eq!(decode_key_bytes("●".as_bytes()), Some((UnixKey::Char('●'), 3)));
    }
}
