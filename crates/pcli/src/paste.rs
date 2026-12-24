// Engineered by uncoalesced
//! Claude CLI-style `[Pasted text #N]` / `[Image #N]` chips, zero-dep OS clipboard image reader
//! (Win32 `CF_PNG`/`CF_DIB` with pure-`std` PNG encoder; macOS/Linux via `term_unix`),
//! macOS shortcut hints, and self-contained `/export --html` renderer.

use llm::{ImagePart, Message};
use std::collections::BTreeMap;

pub const MAX_PASTED_TEXT_BYTES: usize = 2 * 1024 * 1024;
pub const AUTO_CHIP_TEXT_THRESHOLD: usize = 120;

#[derive(Debug, Clone)]
pub enum PasteItem {
    Text(String),
    Image { mime: String, data_b64: String, raw_bytes: usize },
}

#[derive(Debug, Default, Clone)]
pub struct PasteStore {
    next_text_id: usize,
    next_img_id: usize,
    items: BTreeMap<String, PasteItem>,
}

impl PasteStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Store pasted text (capped at 2 MiB) and return its compact chip token, e.g. `[Pasted text #1]`.
    pub fn insert_text(&mut self, text: &str) -> (String, bool) {
        let mut truncated = false;
        let stored = if text.len() > MAX_PASTED_TEXT_BYTES {
            truncated = true;
            let mut cut = MAX_PASTED_TEXT_BYTES;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text[..cut].to_string()
        } else {
            text.to_string()
        };
        self.next_text_id += 1;
        let chip = format!("[Pasted text #{}]", self.next_text_id);
        self.items.insert(chip.clone(), PasteItem::Text(stored));
        (chip, truncated)
    }

    /// Store pasted image bytes (base64-encoded) and return its compact chip token, e.g. `[Image #1]`.
    pub fn insert_image(&mut self, mime: &str, bytes: &[u8]) -> String {
        self.next_img_id += 1;
        let chip = format!("[Image #{}]", self.next_img_id);
        let data_b64 = tools::media::base64_encode(bytes);
        self.items.insert(
            chip.clone(),
            PasteItem::Image {
                mime: mime.to_string(),
                data_b64,
                raw_bytes: bytes.len(),
            },
        );
        chip
    }

    pub fn should_chip_text(text: &str) -> bool {
        text.contains('\n') || text.len() > AUTO_CHIP_TEXT_THRESHOLD
    }

    /// Find the first stored chip token currently present in `input`.
    pub fn first_chip_in(&self, input: &str) -> Option<String> {
        let mut best: Option<(usize, &str)> = None;
        for key in self.items.keys() {
            if let Some(pos) = input.find(key.as_str()) {
                if best.map(|(bp, _)| pos < bp).unwrap_or(true) {
                    best = Some((pos, key.as_str()));
                }
            }
        }
        best.map(|(_, k)| k.to_string())
    }

    pub fn get_text(&self, chip: &str) -> Option<&str> {
        match self.items.get(chip) {
            Some(PasteItem::Text(t)) => Some(t.as_str()),
            _ => None,
        }
    }

    pub fn update_text(&mut self, chip: &str, updated: String) -> bool {
        if let Some(PasteItem::Text(t)) = self.items.get_mut(chip) {
            let mut s = updated;
            if s.len() > MAX_PASTED_TEXT_BYTES {
                let mut cut = MAX_PASTED_TEXT_BYTES;
                while !s.is_char_boundary(cut) {
                    cut -= 1;
                }
                s.truncate(cut);
            }
            *t = s;
            true
        } else {
            false
        }
    }

    pub fn describe(&self, chip: &str) -> Option<String> {
        match self.items.get(chip)? {
            PasteItem::Text(t) => {
                let lines = t.lines().count().max(1);
                Some(format!("{chip}: {} bytes, {lines} line(s)", t.len()))
            }
            PasteItem::Image { mime, raw_bytes, .. } => {
                Some(format!("{chip}: {mime}, {raw_bytes} bytes"))
            }
        }
    }

    /// Expand all `[Pasted text #N]` and `[Image #N]` chips present in `prompt`.
    /// Chips not consumed are left in place if unknown.
    pub fn expand(&self, prompt: &str) -> (String, Vec<ImagePart>) {
        let mut text = prompt.to_string();
        let mut images = Vec::new();
        for (chip, item) in &self.items {
            if !text.contains(chip.as_str()) {
                continue;
            }
            match item {
                PasteItem::Text(body) => {
                    text = text.replace(chip.as_str(), body.as_str());
                }
                PasteItem::Image { mime, data_b64, .. } => {
                    text = text.replace(chip.as_str(), "").trim().to_string();
                    images.push(ImagePart {
                        mime: mime.clone(),
                        data_b64: data_b64.clone(),
                        label: chip.clone(),
                    });
                }
            }
        }
        (text, images)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.next_text_id = 0;
        self.next_img_id = 0;
    }
}

pub fn platform_shortcut_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd+V text · Option+V image · Up inspect chip · Shift+Tab mode"
    } else {
        "Ctrl+V text · Alt+V image · Up inspect chip · Shift+Tab mode"
    }
}

// ---------------------------------------------------------------------------
// Zero-dependency pure-std PNG encoder (stored DEFLATE blocks)
// ---------------------------------------------------------------------------

#[cfg_attr(not(windows), allow(dead_code))]
fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg_attr(not(windows), allow(dead_code))]
fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg_attr(not(windows), allow(dead_code))]
fn write_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut buf = Vec::with_capacity(4 + data.len());
    buf.extend_from_slice(kind);
    buf.extend_from_slice(data);
    out.extend_from_slice(&crc32(&buf).to_be_bytes());
}

/// Encode raw RGBA8 pixels (`width * height * 4` bytes) into a valid PNG using stored DEFLATE blocks.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or("image dimensions overflow")?;
    let expected = row_bytes
        .checked_mul(height as usize)
        .ok_or("image dimensions overflow")?;
    if rgba.len() != expected || width == 0 || height == 0 {
        return Err("invalid RGBA buffer length for dimensions".into());
    }
    let mut raw = Vec::with_capacity((row_bytes + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // filter type 0 (None)
        raw.extend_from_slice(&rgba[y * row_bytes..(y + 1) * row_bytes]);
    }
    // zlib wrapper (CMF=0x78, FLG=0x01) + stored DEFLATE blocks (max 65535 bytes each)
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < raw.len() {
        let rem = raw.len() - offset;
        let len = rem.min(65535);
        let is_last = offset + len == raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

/// Read an image from the OS clipboard as `(mime, bytes)`.
pub fn get_clipboard_image() -> Option<(String, Vec<u8>)> {
    #[cfg(windows)]
    {
        return win32_clip::get_clipboard_image();
    }
    #[cfg(unix)]
    {
        return crate::term_unix::get_clipboard_image();
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

#[cfg(windows)]
mod win32_clip {
    use super::encode_rgba_png;

    const CF_DIB: u32 = 8;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(h_wnd_new_owner: isize) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(u_format: u32) -> isize;
        fn RegisterClipboardFormatW(lpsz_format: *const u16) -> u32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalLock(h_mem: isize) -> *mut u16;
        fn GlobalUnlock(h_mem: isize) -> i32;
        fn GlobalSize(h_mem: isize) -> usize;
    }

    pub fn get_clipboard_image() -> Option<(String, Vec<u8>)> {
        unsafe {
            if OpenClipboard(0) == 0 {
                return None;
            }
            // Prefer native PNG format when provided by browsers / Snipping Tool
            let png_name: Vec<u16> = "PNG\0".encode_utf16().collect();
            let cf_png = RegisterClipboardFormatW(png_name.as_ptr());
            if cf_png != 0 {
                let h = GetClipboardData(cf_png);
                if h != 0 {
                    let sz = GlobalSize(h);
                    let ptr = GlobalLock(h) as *const u8;
                    if !ptr.is_null() && sz > 0 && sz <= 16 * 1024 * 1024 {
                        let bytes = std::slice::from_raw_parts(ptr, sz).to_vec();
                        let _ = GlobalUnlock(h);
                        let _ = CloseClipboard();
                        return Some(("image/png".into(), bytes));
                    }
                    if !ptr.is_null() {
                        let _ = GlobalUnlock(h);
                    }
                }
            }
            // Fallback: convert 24-bit or 32-bit uncompressed CF_DIB into PNG
            let h = GetClipboardData(CF_DIB);
            if h == 0 {
                let _ = CloseClipboard();
                return None;
            }
            let sz = GlobalSize(h);
            let ptr = GlobalLock(h) as *const u8;
            if ptr.is_null() || sz < 40 || sz > 32 * 1024 * 1024 {
                if !ptr.is_null() {
                    let _ = GlobalUnlock(h);
                }
                let _ = CloseClipboard();
                return None;
            }
            let dib = std::slice::from_raw_parts(ptr, sz).to_vec();
            let _ = GlobalUnlock(h);
            let _ = CloseClipboard();
            dib_to_png(&dib).map(|b| ("image/png".into(), b))
        }
    }

    fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
        let hdr_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
        if hdr_size < 40 || dib.len() < hdr_size {
            return None;
        }
        let width_i = i32::from_le_bytes(dib[4..8].try_into().ok()?);
        let height_i = i32::from_le_bytes(dib[8..12].try_into().ok()?);
        let bpp = u16::from_le_bytes(dib[14..16].try_into().ok()?);
        let comp = u32::from_le_bytes(dib[16..20].try_into().ok()?);
        if width_i <= 0 || height_i == 0 || (comp != 0 && comp != 3) || (bpp != 24 && bpp != 32) {
            return None;
        }
        let w = width_i as usize;
        let top_down = height_i < 0;
        let h = height_i.unsigned_abs() as usize;
        if w > 8192 || h > 8192 {
            return None;
        }
        let px_off = hdr_size + if comp == 3 && hdr_size == 40 { 12 } else { 0 };
        let stride = ((w * bpp as usize + 31) / 32) * 4;
        if dib.len() < px_off + stride * h {
            return None;
        }
        let mut rgba = vec![255u8; w * h * 4];
        for y in 0..h {
            let src_y = if top_down { y } else { h - 1 - y };
            let src_row = &dib[px_off + src_y * stride..];
            for x in 0..w {
                let dst = (y * w + x) * 4;
                if bpp == 32 {
                    let s = x * 4;
                    rgba[dst] = src_row[s + 2];
                    rgba[dst + 1] = src_row[s + 1];
                    rgba[dst + 2] = src_row[s];
                    rgba[dst + 3] = 255;
                } else {
                    let s = x * 3;
                    rgba[dst] = src_row[s + 2];
                    rgba[dst + 1] = src_row[s + 1];
                    rgba[dst + 2] = src_row[s];
                    rgba[dst + 3] = 255;
                }
            }
        }
        encode_rgba_png(w as u32, h as u32, &rgba).ok()
    }
}

// ---------------------------------------------------------------------------
// Self-contained HTML session export (zero external CDN, zero JS, zero telemetry)
// ---------------------------------------------------------------------------

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn export_history_html(history: &[Message]) -> String {
    let mut body = String::new();
    for m in history {
        match m {
            Message::User(t) => {
                body.push_str("<section class=\"msg user\"><h2>User</h2><pre>");
                body.push_str(&html_escape(agent::prompts::strip_guidance(t)));
                body.push_str("</pre></section>\n");
            }
            Message::UserMultimodal { text, images } => {
                body.push_str("<section class=\"msg user\"><h2>User</h2>");
                for img in images {
                    body.push_str(&format!(
                        "<figure><img alt=\"{}\" src=\"data:{};base64,{}\"/><figcaption>{}</figcaption></figure>",
                        html_escape(&img.label),
                        html_escape(&img.mime),
                        html_escape(&img.data_b64),
                        html_escape(&img.label),
                    ));
                }
                if !text.is_empty() {
                    body.push_str("<pre>");
                    body.push_str(&html_escape(agent::prompts::strip_guidance(text)));
                    body.push_str("</pre>");
                }
                body.push_str("</section>\n");
            }
            Message::Assistant { text, tool_calls, .. } => {
                body.push_str("<section class=\"msg assistant\"><h2>Assistant</h2>");
                if !text.is_empty() {
                    body.push_str("<pre>");
                    body.push_str(&html_escape(text));
                    body.push_str("</pre>");
                }
                for tc in tool_calls {
                    body.push_str("<div class=\"tool\"><strong>Tool call:</strong> ");
                    body.push_str(&html_escape(&tc.name));
                    body.push_str("<pre>");
                    body.push_str(&html_escape(&pjson::dumps(&tc.args)));
                    body.push_str("</pre></div>");
                }
                body.push_str("</section>\n");
            }
            Message::ToolResults(rs) => {
                body.push_str("<section class=\"msg tool-results\"><h2>Tool Results</h2>");
                for r in rs {
                    let cls = if r.is_error { "err" } else { "ok" };
                    body.push_str(&format!(
                        "<div class=\"tool {cls}\"><strong>{}</strong><pre>{}</pre></div>",
                        html_escape(&r.name),
                        html_escape(&r.content),
                    ));
                }
                body.push_str("</section>\n");
            }
        }
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>Peridot Session Export</title>\
<style>\
:root{{--bg:#FAF3E6;--fg:#2B2622;--card:#FFFDF8;--accent:#556A40;--border:#E0D3BF;--muted:#7C6A58}}\
@media(prefers-color-scheme:dark){{:root{{--bg:#121412;--fg:#EFF9F0;--card:#1A1E1A;--accent:#748E54;--border:#2D342D;--muted:#A18276}}}}\
body{{margin:0;padding:24px;background:var(--bg);color:var(--fg);font:14px/1.5 ui-monospace,SFMono-Regular,Consolas,monospace}}\
main{{max-width:960px;margin:0 auto}}\
h1{{color:var(--accent);border-bottom:1px solid var(--border);padding-bottom:8px}}\
.msg{{background:var(--card);border:1px solid var(--border);border-radius:8px;padding:12px 16px;margin:12px 0}}\
.msg h2{{margin:0 0 8px;font-size:12px;text-transform:uppercase;color:var(--muted)}}\
pre{{white-space:pre-wrap;word-break:break-word;margin:0}}\
img{{max-width:100%;border-radius:6px;border:1px solid var(--border)}}\
.tool{{margin-top:8px;padding:8px;border-left:3px solid var(--accent);background:rgba(127,127,127,.06)}}\
.tool.err{{border-left-color:#EF2D56}}\
</style></head><body><main><h1>Peridot CLI Session Export</h1>\n{body}</main></body></html>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_chips_cap_expand_and_inline_edit() {
        let mut store = PasteStore::new();
        let (c1, trunc) = store.insert_text("line 1\nline 2");
        assert_eq!(c1, "[Pasted text #1]");
        assert!(!trunc);
        assert!(store.update_text(&c1, "edited body".into()));
        assert_eq!(store.get_text(&c1), Some("edited body"));

        let c2 = store.insert_image("image/png", &[0x89, b'P', b'N', b'G']);
        assert_eq!(c2, "[Image #1]");

        assert_eq!(store.first_chip_in("check [Pasted text #1] now"), Some("[Pasted text #1]".into()));
        let (text, imgs) = store.expand("analyze [Pasted text #1] and [Image #1]");
        assert_eq!(text, "analyze edited body and");
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].mime, "image/png");
        assert_eq!(imgs[0].label, "[Image #1]");

        let huge = "a".repeat(MAX_PASTED_TEXT_BYTES + 1024);
        let (c3, trunc3) = store.insert_text(&huge);
        assert!(trunc3);
        assert_eq!(store.get_text(&c3).unwrap().len(), MAX_PASTED_TEXT_BYTES);
    }

    #[test]
    fn pure_std_png_encoder_emits_valid_png_envelope() {
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255];
        let png = encode_rgba_png(2, 1, &rgba).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png.windows(4).any(|w| w == b"IHDR"));
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert!(png.ends_with(b"IEND\xaeB`\x82"));
    }

    #[test]
    fn export_html_escapes_scripts_and_embeds_multimodal_images() {
        let hist = vec![
            Message::User("<script>alert(1)</script>".into()),
            Message::UserMultimodal {
                text: "look".into(),
                images: vec![ImagePart {
                    mime: "image/png".into(),
                    data_b64: "AAAA".into(),
                    label: "[Image #1]".into(),
                }],
            },
        ];
        let html = export_history_html(&hist);
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("data:image/png;base64,AAAA"));
        assert!(!html.contains("http://") && !html.contains("https://"));
    }
}
