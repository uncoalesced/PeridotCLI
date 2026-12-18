// Engineered by uncoalesced
//! Zero-regex, single-pass ASCII scenario classifier targeting < 0.5 ms over 256 scenarios.

use super::scenarios::{ScenarioDef, SCENARIOS};

pub const MAX_COMBINED_DELTA_BYTES: usize = 700;

fn contains_token_or_phrase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    if needle.contains(' ') || needle.contains('-') || needle.contains('_') || needle.contains('.') || needle.contains('/') {
        return haystack.contains(needle);
    }
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.len() > hb.len() {
        return false;
    }
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + nb.len();
        let left_ok = pos == 0 || !hb[pos - 1].is_ascii_alphanumeric();
        let right_ok = end == hb.len() || !hb[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

/// Rank and select up to 2 distinct-domain scenarios whose combined delta fits in 700 bytes.
pub fn select_scenarios(
    prompt: &str,
    workspace_exts: &[&str],
    tool_names: &[&str],
    allow_diffusion: bool,
) -> Vec<&'static ScenarioDef> {
    if prompt.trim().is_empty() && workspace_exts.is_empty() && tool_names.is_empty() {
        return Vec::new();
    }
    let lower_prompt = prompt.to_ascii_lowercase();
    let lower_exts: Vec<String> = workspace_exts
        .iter()
        .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
        .collect();
    let lower_tools: Vec<String> = tool_names
        .iter()
        .map(|t| t.to_ascii_lowercase())
        .collect();

    let mut best1: Option<(u32, &'static ScenarioDef)> = None;
    let mut best2: Option<(u32, &'static ScenarioDef)> = None;

    for s in SCENARIOS {
        if s.requires_diffusion_opt_in && !allow_diffusion {
            continue;
        }
        let mut score = 0u32;
        if !lower_prompt.is_empty() {
            for kw in s.keywords {
                if contains_token_or_phrase(&lower_prompt, kw) {
                    score += if kw.contains(' ') || kw.len() >= 8 { 4 } else { 3 };
                }
            }
        }
        for ext in s.exts {
            if lower_exts.iter().any(|e| e == ext) {
                score += 1;
            }
        }
        for hint in s.tools_hint {
            if lower_tools.iter().any(|t| t.contains(hint)) {
                score += 1;
            }
        }
        if score == 0 {
            continue;
        }
        let candidate = (score, s);
        match best1 {
            None => best1 = Some(candidate),
            Some((s1, _)) if score > s1 => {
                best2 = best1;
                best1 = Some(candidate);
            }
            Some(_) => match best2 {
                None => best2 = Some(candidate),
                Some((s2, _)) if score > s2 => best2 = Some(candidate),
                _ => {}
            },
        }
    }

    let Some((top_score, first)) = best1 else {
        return Vec::new();
    };
    if top_score < 3 {
        return Vec::new();
    }
    let mut out = vec![first];
    if let Some((sec_score, second)) = best2 {
        if second.domain != first.domain
            && sec_score >= 4
            && sec_score * 2 >= top_score
            && first.delta.len() + second.delta.len() + 2 <= MAX_COMBINED_DELTA_BYTES
        {
            out.push(second);
        }
    }
    out
}
