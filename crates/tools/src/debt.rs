// Engineered by uncoalesced
//! Native zero-dependency `shortcut:` / `ponytail:` debt ledger scanner.

use std::fs;
use std::path::Path;

const MAX_SCAN_FILE_BYTES: u64 = 256 * 1024;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", "dist", "build", ".peridot", "__pycache__", "vendor"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebtMarker {
    pub file: String,
    pub line: usize,
    pub summary: String,
    pub ceiling: Option<String>,
    pub upgrade: Option<String>,
    pub no_trigger: bool,
}

fn find_marker_payload(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    for prefix in ["//", "#", "/*"] {
        let mut start = 0usize;
        while let Some(rel) = line[start..].find(prefix) {
            let pos = start + rel;
            let after = &line[pos + prefix.len()..];
            let trimmed = after.trim_start();
            for tag in ["shortcut:", "ponytail:"] {
                if let Some(rest) = trimmed.strip_prefix(tag) {
                    let clean = rest.trim().trim_end_matches("*/").trim();
                    return Some(clean);
                }
            }
            if pos + 1 >= bytes.len() {
                break;
            }
            start = pos + 1;
        }
    }
    None
}

fn parse_marker(rel_file: String, line_no: usize, payload: &str) -> DebtMarker {
    let parts: Vec<&str> = payload.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    match parts.as_slice() {
        [] => DebtMarker {
            file: rel_file,
            line: line_no,
            summary: "(empty marker)".into(),
            ceiling: None,
            upgrade: None,
            no_trigger: true,
        },
        [only] => DebtMarker {
            file: rel_file,
            line: line_no,
            summary: (*only).to_string(),
            ceiling: Some((*only).to_string()),
            upgrade: None,
            no_trigger: true,
        },
        [ceiling, rest @ ..] => {
            let upgrade = rest.join(", ");
            let no_trigger = upgrade.trim().is_empty();
            DebtMarker {
                file: rel_file,
                line: line_no,
                summary: (*ceiling).to_string(),
                ceiling: Some((*ceiling).to_string()),
                upgrade: if no_trigger { None } else { Some(upgrade) },
                no_trigger,
            }
        }
    }
}

pub fn scan_debt(root: &Path) -> Vec<DebtMarker> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if !SKIP_DIRS.iter().any(|s| s.eq_ignore_ascii_case(name)) {
                    stack.push(p);
                }
                continue;
            }
            if !p.is_file() {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&p) else { continue };
            if meta.file_type().is_symlink() || meta.len() > MAX_SCAN_FILE_BYTES {
                continue;
            }
            let Ok(text) = fs::read_to_string(&p) else { continue };
            let rel = crate::show(p.strip_prefix(root).unwrap_or(&p));
            for (idx, line) in text.lines().enumerate() {
                if let Some(payload) = find_marker_payload(line) {
                    out.push(parse_marker(rel.clone(), idx + 1, payload));
                }
            }
        }
    }
    out.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
    out
}

pub fn format_debt_report(markers: &[DebtMarker]) -> String {
    if markers.is_empty() {
        return "No shortcut debt. Clean ledger.".to_string();
    }
    let mut lines = Vec::with_capacity(markers.len() + 1);
    let mut no_trigger_count = 0usize;
    for m in markers {
        if m.no_trigger {
            no_trigger_count += 1;
        }
        let ceiling = m.ceiling.as_deref().unwrap_or("unspecified");
        let upgrade = m.upgrade.as_deref().unwrap_or("no-trigger");
        lines.push(format!("{}:{}, {}. ceiling: {}. upgrade: {}.", m.file, m.line, m.summary, ceiling, upgrade));
    }
    lines.push(format!("{} markers, {} with no trigger.", markers.len(), no_trigger_count));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debt_scanner_parses_ceiling_trigger_and_flags_no_trigger() {
        let tmp = crate::test_scratch_dir("debt_scan");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(
            tmp.join("src/lib.rs"),
            "\
// keyboard shortcut: Ctrl+K should not count
// shortcut: max 100 entries in memory, upgrade to SQLite when > 100
// ponytail: linear scan only
/* shortcut: fixed 8 KiB buffer, stream when files exceed 8 KiB */
",
        )
        .unwrap();
        fs::write(
            tmp.join("script.py"),
            "# shortcut: single retry\n",
        )
        .unwrap();

        let markers = scan_debt(&tmp);
        assert_eq!(markers.len(), 4, "got: {markers:?}");
        assert_eq!(markers[0].file, "script.py");
        assert!(markers[0].no_trigger);
        assert_eq!(markers[1].line, 2);
        assert!(!markers[1].no_trigger);
        assert_eq!(markers[1].upgrade.as_deref(), Some("upgrade to SQLite when > 100"));
        assert!(markers[2].no_trigger);
        assert!(!markers[3].no_trigger);

        let report = format_debt_report(&markers);
        assert!(report.contains("4 markers, 2 with no trigger."));

        let _ = fs::remove_dir_all(&tmp);
    }
}
