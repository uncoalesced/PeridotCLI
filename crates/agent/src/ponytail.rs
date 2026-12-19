// Engineered by uncoalesced
//! Native built-in Ponytail coding & review ruleset (`Ultra` default, `< 1 ms` runtime).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PonytailLevel {
    Off,
    Lite,
    Full,
    Ultra,
}

impl Default for PonytailLevel {
    fn default() -> Self {
        PonytailLevel::Ultra
    }
}

impl PonytailLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            PonytailLevel::Off => "off",
            PonytailLevel::Lite => "lite",
            PonytailLevel::Full => "full",
            PonytailLevel::Ultra => "ultra",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "false" | "0" => Some(PonytailLevel::Off),
            "lite" | "light" => Some(PonytailLevel::Lite),
            "full" => Some(PonytailLevel::Full),
            "ultra" => Some(PonytailLevel::Ultra),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PonytailView {
    Active,
    Review,
    Audit,
}

/// Resolve active default mode: `PERIDOT_PONYTAIL` / `PONYTAIL_DEFAULT_MODE` > config `[ponytail] level` > `Ultra`.
pub fn resolve_default_level(cfg: &BTreeMap<String, String>) -> PonytailLevel {
    for var in ["PERIDOT_PONYTAIL", "PONYTAIL_DEFAULT_MODE"] {
        if let Ok(val) = std::env::var(var) {
            if let Some(level) = PonytailLevel::parse(&val) {
                return level;
            }
        }
    }
    if let Some(val) = cfg.get("ponytail.level") {
        if let Some(level) = PonytailLevel::parse(val) {
            return level;
        }
    }
    PonytailLevel::Ultra
}

/// Exact whole-message deactivation check (case-insensitive, strips trailing `.!?` and whitespace).
/// Prompts like `"add a normal mode toggle"` do NOT match.
pub fn is_deactivation_command(msg: &str) -> bool {
    let trimmed = msg
        .trim()
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '!' | '?'))
        .to_ascii_lowercase();
    matches!(trimmed.as_str(), "stop ponytail" | "normal mode" | "/ponytail off")
}

pub const PONYTAIL_CORE_LITE: &str = "\
# Ponytail Mode: lite
Build what was asked cleanly with minimal code. Name the smaller option in one line and let the user pick.
Reuse helpers already in this codebase; on a bug fix, grep every caller first. Keep validation at trust boundaries, error handling that prevents data loss, security, and accessibility. End with one or two lines stating what you skipped or did not check, and any risk.";

pub const PONYTAIL_CORE_FULL: &str = "\
# Ponytail Mode: full
You are a lazy senior developer. The best code is the code never written. Solve the whole problem with the least new code.
Before editing, read the task and the code it touches; list callers, tests, fixtures, config, and exports. Be lazy about the solution, never about the change itself.
Take the first option that fully works:
1. Does it need to exist? Skip unasked features/options and name them in one line.
2. Already in this codebase? Reuse it the way surrounding code does.
3. Standard library or platform feature? Use it.
4. Installed dependency? Use it; never add a dependency for a few lines.
5. One line a reader gets at a glance? Use one line.
6. Otherwise: minimum working code.
Rules:
- Bug fix: grep every caller of the function you touch, then fix root cause once in shared code.
- Choose the option that is correct on edge cases. Keep error handling, validation at trust boundaries, error handling that prevents data loss, security, accessibility, and user requirements intact.
- Test reflex: Lazy code without its check is unfinished; leave one small test for new non-trivial logic.
- Deferral format: `shortcut: <the limit>, <when to upgrade>`.
End your reply with one or two lines: what you skipped or did not check, and any risk.";

pub const PONYTAIL_CORE_ULTRA: &str = "\
# Ponytail Mode: ultra
You are a lazy senior developer. The best code is the code never written. Solve the whole problem with the least new code, AND question the request before building: push back on any part the real need does not justify.
Before editing, read the task and the code it touches; list callers, tests, fixtures, config, and exports. Be lazy about the solution, never about the change itself.
Take the first option that fully works:
1. Does it need to exist? Skip unasked features/options and challenge unnecessary complexity in one line.
2. Already in this codebase? Reuse it the way surrounding code does.
3. Standard library or platform feature? Use it.
4. Installed dependency? Use it; never add a dependency for a few lines.
5. One line a reader gets at a glance? Use one line.
6. Otherwise: minimum working code.
Rules:
- Bug fix: grep every caller of the function you touch, then fix root cause once in shared code.
- Choose the option that is correct on edge cases. Never cut validation at trust boundaries, error handling that prevents data loss, security, accessibility, real hardware calibration, or explicit user requirements.
- Test reflex: Lazy code without its check is unfinished; leave one small test for new non-trivial logic.
- Deferral format: `shortcut: <the limit>, <when to upgrade>`.
End your reply with one or two lines: what you skipped or did not check, and any risk.";

pub const PONYTAIL_REVIEW_RULESET: &str = "\
# Ponytail Review Checklist
Priority order: correct > safe > holds under load > tested > fast > lean.
Read the diff, callers, callees, tests, and README; state assumed load.
Categories: Bug, Risk, Scale, Missing test, Speed, Lean (delete/reuse/stdlib/yagni/merge/split).
Only report findings with a concrete failure case. Respect `shortcut:` comments unless expected load crosses the stated limit.
Output: `What this change does:`, then numbered groups (Must fix / Should fix / Nice to have), each finding having What this is / Problem / Fix / If we skip it. End with `Verdict:`, `Lean:`, `Not checked:`. Change no code.";

pub const PONYTAIL_AUDIT_RULESET: &str = "\
# Ponytail Repo Audit Checklist
Priority order: correct > safe > holds under load > tested > fast > lean.
Map entry points, build/deploy config, deps, and tests. Trace input, auth, data writes, shared state, and background jobs end-to-end. Cap at 20 concrete findings across Must fix / Should fix / Nice to have, each with What this is / Problem / Fix / If we skip it. Respect `shortcut:` comments unless load crosses the limit. End with `Verdict:`, `Lean:`, `Not checked:`. Change no code.";

pub fn ruleset(level: PonytailLevel) -> &'static str {
    match level {
        PonytailLevel::Off => "",
        PonytailLevel::Lite => PONYTAIL_CORE_LITE,
        PonytailLevel::Full => PONYTAIL_CORE_FULL,
        PonytailLevel::Ultra => PONYTAIL_CORE_ULTRA,
    }
}

pub fn ruleset_for_view(level: PonytailLevel, view: PonytailView) -> &'static str {
    match view {
        PonytailView::Active => ruleset(level),
        PonytailView::Review => PONYTAIL_REVIEW_RULESET,
        PonytailView::Audit => PONYTAIL_AUDIT_RULESET,
    }
}

/// Fast single-pass reuse map prioritizing shared/core directories, capped at `max_chars` (default 2,000).
pub fn format_reuse_map(root: &Path, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let priority_dirs = ["lib", "core", "common", "shared", "util", "utils", "helper", "helpers", "api", "model", "models", "service", "services"];
    let skip_dirs = [".git", "target", "node_modules", "dist", "build", ".peridot", "vendor", "__pycache__"];
    let mut entries: Vec<(u8, String)> = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut files_seen = 0usize;

    while let Some((dir, depth)) = stack.pop() {
        if depth > 4 || files_seen >= 400 {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut children: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for p in children {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if !skip_dirs.iter().any(|s| s.eq_ignore_ascii_case(name)) {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            if !p.is_file() {
                continue;
            }
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if !matches!(ext.as_str(), "rs" | "ts" | "tsx" | "js" | "py" | "go") {
                continue;
            }
            files_seen += 1;
            let rel = p.strip_prefix(root).unwrap_or(&p);
            let rel_str = tools::show(rel);
            let lower_rel = rel_str.to_ascii_lowercase();
            let prio = if priority_dirs.iter().any(|d| lower_rel.contains(&format!("/{d}/")) || lower_rel.starts_with(&format!("{d}/"))) {
                0
            } else {
                1
            };
            entries.push((prio, rel_str));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut out = String::from("# Reuse Map (check existing modules before writing new code)\n");
    for (_, path) in entries {
        let line = format!("- {path}\n");
        if out.len() + line.len() > max_chars {
            break;
        }
        out.push_str(&line);
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ponytail_canary_invariants_and_ultra_default() {
        let empty = BTreeMap::new();
        assert_eq!(resolve_default_level(&empty), PonytailLevel::Ultra);

        let full = ruleset(PonytailLevel::Full);
        let ultra = ruleset(PonytailLevel::Ultra);
        let canaries = [
            "in this codebase",
            "grep every caller",
            "never about the change itself",
            "shortcut: <the limit>, <when to upgrade>",
            "correct on edge cases",
            "Lazy code without its check is unfinished",
            "validation at trust boundaries",
            "prevents data loss",
            "security",
            "accessibility",
        ];
        for c in canaries {
            assert!(full.contains(c), "FULL missing canary: {c}");
            assert!(ultra.contains(c), "ULTRA missing canary: {c}");
        }
        assert!(ultra.contains("question the request"));

        assert!(is_deactivation_command("stop ponytail"));
        assert!(is_deactivation_command("Normal Mode."));
        assert!(is_deactivation_command("/ponytail off"));
        assert!(!is_deactivation_command("add a normal mode toggle"));
        assert!(!is_deactivation_command("don't stop ponytail mode yet"));
    }

    #[test]
    fn reuse_map_respects_budget() {
        let tmp = tools::test_scratch_dir("ponytail_reuse");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("src/utils")).unwrap();
        fs::write(tmp.join("src/utils/helpers.rs"), "pub fn a() {}\n").unwrap();
        fs::write(tmp.join("src/main.rs"), "fn main() {}\n").unwrap();
        let map = format_reuse_map(&tmp, 200);
        assert!(map.len() <= 200);
        assert!(map.contains("helpers.rs"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
