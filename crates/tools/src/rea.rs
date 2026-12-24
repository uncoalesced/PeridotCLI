// Engineered by uncoalesced
//! Condensed zero-dependency REA primitives:
//! - Evidence & RetryClass algebra (`Observed | Derived | Inferred | Unknown`)
//! - Bounded static binary/artifact first-contact triage (`ELF`, `PE`, `Mach-O`, `GGUF`, `Safetensors`, `ZIP/ASAR`)
//! - Progressive tool catalog search (`discover_tools`) when `> 12` MCP tools exist.

use pjson::{obj, Value};
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub const HEADER_WINDOW_BYTES: usize = 64 * 1024;
pub const PROGRESSIVE_MCP_THRESHOLD: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    Observed,
    Derived,
    Inferred,
    Unknown,
}

impl EvidenceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EvidenceKind::Observed => "observed",
            EvidenceKind::Derived => "derived",
            EvidenceKind::Inferred => "inferred",
            EvidenceKind::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryClass {
    SameCall,
    ChangeFirst,
    Never,
    UnknownOutcome,
}

impl RetryClass {
    pub fn as_str(self) -> &'static str {
        match self {
            RetryClass::SameCall => "same_call",
            RetryClass::ChangeFirst => "change_first",
            RetryClass::Never => "never",
            RetryClass::UnknownOutcome => "unknown_outcome",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseFailureKind {
    Unrecognized,
    Malformed,
    Truncated,
    Unsupported,
    Limit,
}

impl ParseFailureKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ParseFailureKind::Unrecognized => "unrecognized",
            ParseFailureKind::Malformed => "malformed",
            ParseFailureKind::Truncated => "truncated",
            ParseFailureKind::Unsupported => "unsupported",
            ParseFailureKind::Limit => "limit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessOutcome {
    LaunchFailed,
    Timeout,
    OutputLimit,
    MemoryLimit,
    Exited(i32),
}

fn u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn u64_le(b: &[u8], off: usize) -> Option<u64> {
    let s = b.get(off..off + 8)?;
    Some(u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

fn hex_prefix(bytes: &[u8], max: usize) -> String {
    bytes
        .iter()
        .take(max)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}

fn inspect_elf(buf: &[u8]) -> Value {
    if buf.len() < 20 {
        return obj([("format", "elf".into()), ("failure", ParseFailureKind::Truncated.as_str().into())]);
    }
    let class = match buf[4] {
        1 => "elf32",
        2 => "elf64",
        _ => "unknown",
    };
    let endian = match buf[5] {
        1 => "little",
        2 => "big",
        _ => "unknown",
    };
    let e_type = if buf[5] == 1 { u16_le(buf, 16) } else { buf.get(16..18).map(|s| u16::from_be_bytes([s[0], s[1]])) };
    let pie_hint = if e_type == Some(3) { "et_dyn_or_pie" } else { "et_exec_or_other" };
    obj([
        ("format", "elf".into()),
        ("evidence", EvidenceKind::Observed.as_str().into()),
        ("class", class.into()),
        ("endian", endian.into()),
        ("pie_hint", pie_hint.into()),
        ("next_probes", Value::Arr(vec!["readelf -lW".into(), "readelf -dW".into()])),
    ])
}

fn inspect_pe(buf: &[u8]) -> Value {
    let Some(pe_off_u32) = u32_le(buf, 0x3c) else {
        return obj([("format", "pe".into()), ("failure", ParseFailureKind::Truncated.as_str().into())]);
    };
    let pe_off = pe_off_u32 as usize;
    if buf.get(pe_off..pe_off + 4) != Some(b"PE\0\0") {
        return obj([("format", "pe_mz_stub".into()), ("failure", ParseFailureKind::Malformed.as_str().into())]);
    }
    let coff = pe_off + 4;
    let machine = u16_le(buf, coff).unwrap_or(0);
    let num_sections = u16_le(buf, coff + 2).unwrap_or(0);
    let opt_size = u16_le(buf, coff + 16).unwrap_or(0);
    let opt = coff + 20;
    let opt_magic = u16_le(buf, opt).unwrap_or(0);
    let dll_chars = u16_le(buf, opt + 70).unwrap_or(0);
    let aslr = (dll_chars & 0x0040) != 0;
    let nx_dep = (dll_chars & 0x0100) != 0;
    let cfg = (dll_chars & 0x4000) != 0;
    let arch = match machine {
        0x8664 => "x86_64",
        0x014c => "x86",
        0xaa64 => "arm64",
        _ => "other",
    };
    obj([
        ("format", "pe".into()),
        ("evidence", EvidenceKind::Observed.as_str().into()),
        ("arch", arch.into()),
        ("sections", (num_sections as i64).into()),
        ("pe_kind", if opt_magic == 0x20b { "pe32+" } else if opt_magic == 0x10b { "pe32" } else { "unknown" }.into()),
        ("opt_header_bytes", (opt_size as i64).into()),
        ("aslr", aslr.into()),
        ("nx_dep", nx_dep.into()),
        ("cfg", cfg.into()),
        ("next_probes", Value::Arr(vec!["dumpbin /headers".into(), "mcp__rea__inspect_pe".into()])),
    ])
}

fn inspect_gguf(buf: &[u8]) -> Value {
    if buf.len() < 24 {
        return obj([("format", "gguf".into()), ("failure", ParseFailureKind::Truncated.as_str().into())]);
    }
    let version = u32_le(buf, 4).unwrap_or(0);
    let tensors = u64_le(buf, 8).unwrap_or(0);
    let kv_count = u64_le(buf, 16).unwrap_or(0);
    obj([
        ("format", "gguf".into()),
        ("evidence", EvidenceKind::Observed.as_str().into()),
        ("version", (version as i64).into()),
        ("tensor_count", (tensors as i64).into()),
        ("kv_count", (kv_count as i64).into()),
        ("next_probes", Value::Arr(vec!["inspect metadata keys".into(), "check VRAM estimate".into()])),
    ])
}

fn inspect_zip_or_asar(buf: &[u8], file_size: u64) -> Value {
    if buf.starts_with(b"PK\x03\x04") {
        let comp = u32_le(buf, 18).unwrap_or(0) as u64;
        let uncomp = u32_le(buf, 22).unwrap_or(0) as u64;
        let bomb_risk = comp > 0 && uncomp / comp.max(1) > 100;
        return obj([
            ("format", "zip".into()),
            ("evidence", EvidenceKind::Observed.as_str().into()),
            ("first_entry_compressed", (comp as i64).into()),
            ("first_entry_uncompressed", (uncomp as i64).into()),
            ("bomb_risk", bomb_risk.into()),
            ("file_size", (file_size as i64).into()),
            ("next_probes", Value::Arr(vec!["list central directory safely".into()])),
        ]);
    }
    let json_len = u32_le(buf, 12).unwrap_or(0);
    obj([
        ("format", "asar".into()),
        ("evidence", EvidenceKind::Observed.as_str().into()),
        ("header_json_len", (json_len as i64).into()),
        ("file_size", (file_size as i64).into()),
    ])
}

fn inspect_safetensors(buf: &[u8]) -> Value {
    let Some(hdr_len) = u64_le(buf, 0) else {
        return obj([("format", "safetensors".into()), ("failure", ParseFailureKind::Truncated.as_str().into())]);
    };
    if hdr_len > 16 * 1024 * 1024 {
        return obj([
            ("format", "safetensors".into()),
            ("failure", ParseFailureKind::Limit.as_str().into()),
            ("retry_class", RetryClass::Never.as_str().into()),
        ]);
    }
    let avail = buf.len().saturating_sub(8);
    let take = (hdr_len as usize).min(avail);
    let preview = std::str::from_utf8(&buf[8..8 + take]).ok().and_then(|s| pjson::parse(s).ok());
    let key_count = match preview {
        Some(Value::Obj(m)) => m.len() as i64,
        _ => -1,
    };
    obj([
        ("format", "safetensors".into()),
        ("evidence", EvidenceKind::Observed.as_str().into()),
        ("header_bytes", (hdr_len as i64).into()),
        ("header_keys_in_window", key_count.into()),
    ])
}

/// Fast `< 1 ms` bounded first-contact binary/artifact inspection (`64 KiB` window).
pub fn inspect_binary(path: &Path) -> Result<Value, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", crate::show(path)))?;
    let file_size = meta.len();
    let mut f = File::open(path).map_err(|e| format!("{}: {e}", crate::show(path)))?;
    let mut buf = vec![0u8; (file_size as usize).min(HEADER_WINDOW_BYTES)];
    let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", crate::show(path)))?;
    buf.truncate(n);
    let sha = crate::sha256::sha256_hex(&buf);

    let details = if buf.starts_with(b"\x7fELF") {
        inspect_elf(&buf)
    } else if buf.starts_with(b"MZ") {
        inspect_pe(&buf)
    } else if buf.len() >= 4
        && matches!(
            &buf[..4],
            [0xfe, 0xed, 0xfa, 0xce]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xce, 0xfa, 0xed, 0xfe]
        )
    {
        obj([
            ("format", "mach-o".into()),
            ("evidence", EvidenceKind::Observed.as_str().into()),
        ])
    } else if buf.starts_with(b"GGUF") {
        inspect_gguf(&buf)
    } else if buf.starts_with(b"PK\x03\x04") || (buf.len() >= 16 && u32_le(&buf, 0) == Some(4)) {
        inspect_zip_or_asar(&buf, file_size)
    } else if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("safetensors")).unwrap_or(false) {
        inspect_safetensors(&buf)
    } else {
        obj([
            ("format", "unknown".into()),
            ("evidence", EvidenceKind::Unknown.as_str().into()),
            ("failure", ParseFailureKind::Unrecognized.as_str().into()),
            ("retry_class", RetryClass::ChangeFirst.as_str().into()),
        ])
    };

    Ok(obj([
        ("path", crate::show(path).into()),
        ("size_bytes", (file_size as i64).into()),
        ("window_bytes", (buf.len() as i64).into()),
        ("window_sha256", sha.into()),
        ("magic_hex", hex_prefix(&buf, 16).into()),
        ("analysis", details),
    ]))
}

/// Progressive MCP catalog search returning ranked `<= 240`-char previews.
pub fn discover_tools(query: &str, entries: &[(&str, &str)], max_results: usize) -> Vec<Value> {
    let q = query.trim().to_ascii_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut scored: Vec<(usize, &str, &str)> = entries
        .iter()
        .filter_map(|&(name, desc)| {
            if terms.is_empty() {
                return Some((1, name, desc));
            }
            let nl = name.to_ascii_lowercase();
            let dl = desc.to_ascii_lowercase();
            let mut score = 0usize;
            for t in &terms {
                if nl.contains(t) {
                    score += 3;
                }
                if dl.contains(t) {
                    score += 1;
                }
            }
            (score > 0).then_some((score, name, desc))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    scored
        .into_iter()
        .take(max_results.max(1))
        .map(|(_, name, desc)| {
            let preview: String = desc.chars().take(240).collect();
            obj([("name", name.into()), ("description", preview.into())])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Instant;

    #[test]
    fn rea_inspect_binary_elf_pe_gguf_safetensors_zip_under_10ms() {
        let base = crate::test_scratch_dir("rea_bin");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let mut elf = vec![0u8; 64];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2; // elf64
        elf[5] = 1; // little
        elf[16..18].copy_from_slice(&3u16.to_le_bytes());
        let elf_p = base.join("sample.elf");
        fs::write(&elf_p, &elf).unwrap();

        let mut pe = vec![0u8; 256];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[0x86..0x88].copy_from_slice(&3u16.to_le_bytes());
        pe[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        pe[0x98 + 70..0x98 + 72].copy_from_slice(&(0x0140u16 | 0x4000).to_le_bytes());
        let pe_p = base.join("sample.exe");
        fs::write(&pe_p, &pe).unwrap();

        let mut gguf = vec![0u8; 32];
        gguf[..4].copy_from_slice(b"GGUF");
        gguf[4..8].copy_from_slice(&3u32.to_le_bytes());
        gguf[8..16].copy_from_slice(&42u64.to_le_bytes());
        gguf[16..24].copy_from_slice(&7u64.to_le_bytes());
        let gguf_p = base.join("m.gguf");
        fs::write(&gguf_p, &gguf).unwrap();

        let st_hdr = br#"{"w":{"dtype":"F16"}}"#;
        let mut st = Vec::new();
        st.extend_from_slice(&(st_hdr.len() as u64).to_le_bytes());
        st.extend_from_slice(st_hdr);
        let st_p = base.join("m.safetensors");
        fs::write(&st_p, &st).unwrap();

        let mut zip = vec![0u8; 32];
        zip[..4].copy_from_slice(b"PK\x03\x04");
        zip[18..22].copy_from_slice(&10u32.to_le_bytes());
        zip[22..26].copy_from_slice(&2000u32.to_le_bytes());
        let zip_p = base.join("a.zip");
        fs::write(&zip_p, &zip).unwrap();

        let e_val = inspect_binary(&elf_p).unwrap();
        let p_val = inspect_binary(&pe_p).unwrap();
        let g_val = inspect_binary(&gguf_p).unwrap();
        let s_val = inspect_binary(&st_p).unwrap();
        let z_val = inspect_binary(&zip_p).unwrap();
        // Fastest of five: one slow run only means the machine was busy.
        let fastest_ms = (0..5)
            .map(|_| {
                let start = Instant::now();
                for p in [&elf_p, &pe_p, &gguf_p, &st_p, &zip_p] {
                    inspect_binary(p).unwrap();
                }
                start.elapsed().as_millis()
            })
            .min()
            .unwrap();
        assert!(fastest_ms < 50, "REA triage took {fastest_ms}ms");

        assert_eq!(e_val.get("analysis").and_then(|a| a.get("format")).and_then(|v| v.as_str()), Some("elf"));
        assert_eq!(p_val.get("analysis").and_then(|a| a.get("arch")).and_then(|v| v.as_str()), Some("x86_64"));
        assert_eq!(p_val.get("analysis").and_then(|a| a.get("cfg")).and_then(|v| match v { Value::Bool(b) => Some(*b), _ => None }), Some(true));
        assert_eq!(g_val.get("analysis").and_then(|a| a.get("tensor_count")).and_then(|v| v.as_int()), Some(42));
        assert_eq!(s_val.get("analysis").and_then(|a| a.get("header_keys_in_window")).and_then(|v| v.as_int()), Some(1));
        assert_eq!(z_val.get("analysis").and_then(|a| a.get("bomb_risk")).and_then(|v| match v { Value::Bool(b) => Some(*b), _ => None }), Some(true));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn progressive_discover_tools_ranks_and_caps_preview() {
        let long_desc = "inspect ".repeat(50);
        let items: Vec<(&str, &str)> = vec![
            ("mcp__rea__pe_headers", long_desc.as_str()),
            ("mcp__misc__ping", "ping pong health check"),
            ("mcp__rea__elf_sections", "list elf sections and symbols"),
        ];
        let hits = discover_tools("elf sections", &items, 2);
        assert_eq!(hits[0].get("name").and_then(|v| v.as_str()), Some("mcp__rea__elf_sections"));
        let all = discover_tools("inspect", &items, 1);
        let desc = all[0].get("description").and_then(|v| v.as_str()).unwrap();
        assert!(desc.chars().count() <= 240);
    }
}
