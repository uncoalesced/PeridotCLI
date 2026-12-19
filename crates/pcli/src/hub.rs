// Engineered by uncoalesced
//! Zero-dependency Hugging Face & Hugging Bay (`huggingbay.xyz`) model discovery,
//! hardware-matched recommendations (2 GB edge -> 1 TB+ clusters), and abliterated/uncensored support.
//! Optional `HF_TOKEN` env var is read only from the environment and never written to disk.

use crate::hardware::{HardwareProfile, HardwareTier};
use pjson::{obj, Value};
use std::path::Path;
use std::process::{Command, Stdio};

pub const HUGGINGBAY_MCP_URL: &str = "https://huggingbay.xyz/api/mcp";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubModelHit {
    pub source: &'static str,
    pub id: String,
    pub downloads: u64,
    pub tags: Vec<String>,
    pub uncensored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecommendedModel {
    pub tier: HardwareTier,
    pub label: String,
    pub repo_hint: String,
    pub quant: String,
    pub est_vram_gb: u64,
    pub parallel_instances: usize,
    pub notes: String,
}

fn is_uncensored_hint(id: &str, tags: &[String]) -> bool {
    let lower = id.to_ascii_lowercase();
    let check = |s: &str| {
        s.contains("abliterated")
            || s.contains("uncensored")
            || s.contains("heretic")
            || s.contains("obliterated")
            || s.contains("huihui")
            || s.contains("dolphin")
    };
    check(&lower) || tags.iter().any(|t| check(&t.to_ascii_lowercase()))
}

/// Hardware-matched model and quantization recommendations across the full 2 GB to 1 TB+ spectrum.
pub fn recommend_for_hardware(hw: &HardwareProfile, uncensored: bool) -> Vec<RecommendedModel> {
    let tag = if uncensored { "abliterated/uncensored " } else { "" };
    match hw.tier {
        HardwareTier::Edge => vec![RecommendedModel {
            tier: hw.tier,
            label: format!("Compact {tag}0.5B-3B"),
            repo_hint: if uncensored {
                "Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF (or abliterated equivalent)".into()
            } else {
                "Qwen/Qwen2.5-Coder-3B-Instruct-GGUF".into()
            },
            quant: "Q4_K_M".into(),
            est_vram_gb: 2,
            parallel_instances: 1,
            notes: "Fits 2-4 GB edge/Termux/CPU-only hosts with ctx 4096.".into(),
        }],
        HardwareTier::Consumer => vec![
            RecommendedModel {
                tier: hw.tier,
                label: format!("Balanced {tag}7B-14B"),
                repo_hint: if uncensored {
                    "huihui-ai/Qwen2.5-Coder-7B-Instruct-abliterated (GGUF)".into()
                } else {
                    "Qwen/Qwen2.5-Coder-7B-Instruct-GGUF".into()
                },
                quant: "Q4_K_M".into(),
                est_vram_gb: 6,
                parallel_instances: 1,
                notes: "Fast single-slot coding model for 6-16 GB consumer GPUs.".into(),
            },
            RecommendedModel {
                tier: hw.tier,
                label: format!("Compact MoE {tag}30B-A3B"),
                repo_hint: "search Hugging Face / Hugging Bay for 30B-A3B Q4_K_M GGUF".into(),
                quant: "IQ4_XS".into(),
                est_vram_gb: 14,
                parallel_instances: 1,
                notes: "Use partial CPU offload when VRAM < 16 GB.".into(),
            },
        ],
        HardwareTier::Workstation => vec![
            RecommendedModel {
                tier: hw.tier,
                label: format!("Workstation {tag}32B-70B"),
                repo_hint: if uncensored {
                    "mradermacher / huihui-ai 32B-70B abliterated GGUF".into()
                } else {
                    "Qwen / DeepSeek 32B-70B coding GGUF".into()
                },
                quant: "Q6_K".into(),
                est_vram_gb: 48,
                parallel_instances: hw.recommended_local_slots.min(4),
                notes: "Supports parallel local slots and co-resident sd-server.".into(),
            },
        ],
        HardwareTier::ClusterUltra => vec![
            RecommendedModel {
                tier: hw.tier,
                label: format!("Multi-Instance {tag}Qwen 4 / 35B-120B Pool"),
                repo_hint: "Qwen 4 / DeepSeek / Mistral Large 4 GGUF (via HF or Hugging Bay)".into(),
                quant: "Q8_0".into(),
                est_vram_gb: (hw.usable_vram_gb / 4).max(32),
                parallel_instances: hw.recommended_local_slots,
                notes: "Run multiple parallel local instances via [engine.instances.<id>] for true local multi-agent orchestration.".into(),
            },
            RecommendedModel {
                tier: hw.tier,
                label: format!("Flagship {tag}235B-671B+ MoE"),
                repo_hint: "Full-precision / Q8_0 / BF16 flagship MoE weights".into(),
                quant: "Q8_0".into(),
                est_vram_gb: hw.usable_vram_gb,
                parallel_instances: (hw.recommended_local_slots / 2).max(2),
                notes: "Maximizes 128 GB-1 TB+ VRAM or unified memory with 128k+ context.".into(),
            },
        ],
    }
}

pub fn parse_hf_models_json(raw: &str) -> Result<Vec<HubModelHit>, String> {
    let val = pjson::parse(raw).map_err(|e| format!("invalid HF JSON: {e}"))?;
    let arr = val.as_arr().ok_or("HF response is not a JSON array")?;
    let mut hits = Vec::new();
    for item in arr {
        let Some(id) = item.get("id").or_else(|| item.get("modelId")).and_then(Value::as_str) else {
            continue;
        };
        let downloads = item.get("downloads").and_then(Value::as_int).unwrap_or(0).max(0) as u64;
        let tags: Vec<String> = item
            .get("tags")
            .and_then(Value::as_arr)
            .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let uncensored = is_uncensored_hint(id, &tags);
        hits.push(HubModelHit {
            source: "huggingface",
            id: id.to_string(),
            downloads,
            tags,
            uncensored,
        });
    }
    Ok(hits)
}

pub fn parse_huggingbay_json(raw: &str) -> Result<Vec<HubModelHit>, String> {
    let val = pjson::parse(raw).map_err(|e| format!("invalid Hugging Bay JSON: {e}"))?;
    let arr = val
        .as_arr()
        .or_else(|| val.get("models").and_then(Value::as_arr))
        .or_else(|| val.get("results").and_then(Value::as_arr))
        .ok_or("Hugging Bay response missing models array")?;
    let mut hits = Vec::new();
    for item in arr {
        let Some(id) = item.get("id").or_else(|| item.get("name")).or_else(|| item.get("slug")).and_then(Value::as_str) else {
            continue;
        };
        let downloads = item.get("downloads").and_then(Value::as_int).unwrap_or(0).max(0) as u64;
        let tags: Vec<String> = item
            .get("tags")
            .and_then(Value::as_arr)
            .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let uncensored = is_uncensored_hint(id, &tags);
        hits.push(HubModelHit {
            source: "huggingbay",
            id: id.to_string(),
            downloads,
            tags,
            uncensored,
        });
    }
    Ok(hits)
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn search_hub(query: &str, source: &str, uncensored: bool, fit_vram_gb: Option<u64>) -> Result<Vec<HubModelHit>, String> {
    let effective_q = if uncensored && !query.to_ascii_lowercase().contains("abliterated") && !query.to_ascii_lowercase().contains("uncensored") {
        format!("{query} abliterated")
    } else {
        query.to_string()
    };
    let enc_q = pct_encode(effective_q.trim());
    let hf_tok = std::env::var("HF_TOKEN").ok().filter(|s| !s.trim().is_empty());
    let mut results = Vec::new();
    let src = source.trim().to_ascii_lowercase();

    if src == "hf" || src == "huggingface" || src == "all" {
        let url = format!("https://huggingface.co/api/models?search={enc_q}&filter=gguf&sort=downloads&limit=15");
        let auth_hdr;
        let hdrs: Vec<(&str, &str)> = if let Some(ref tok) = hf_tok {
            auth_hdr = format!("Bearer {tok}");
            vec![("Authorization", auth_hdr.as_str())]
        } else {
            Vec::new()
        };
        if let Ok((200, body)) = llm::http::get_curl(&url, &hdrs, hf_tok.as_deref(), 20) {
            if let Ok(mut hits) = parse_hf_models_json(&body) {
                results.append(&mut hits);
            }
        }
    }

    if src == "huggingbay" || src == "hb" || src == "all" {
        let mem_q = fit_vram_gb.map(|g| format!("&max_gb={g}")).unwrap_or_default();
        let url = format!("https://huggingbay.xyz/api/models?q={enc_q}&format=gguf{mem_q}");
        if let Ok((200, body)) = llm::http::get_curl(&url, &[], None, 20) {
            if let Ok(mut hits) = parse_huggingbay_json(&body) {
                results.append(&mut hits);
            }
        }
    }

    if uncensored {
        results.sort_by_key(|h| (!h.uncensored, std::cmp::Reverse(h.downloads)));
    }
    Ok(results)
}

/// Resumable download from Hugging Face (`resolve/main/<file>`) into `dest_dir` via `curl -L -C -`.
pub fn pull_hf_file(repo: &str, file: &str, dest_dir: &Path) -> Result<String, String> {
    if repo.contains("..") || file.contains("..") || !repo.contains('/') {
        return Err("invalid repo/file path (expected owner/repo and relative filename)".into());
    }
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let fname = Path::new(file)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("invalid filename")?;
    let dest = dest_dir.join(fname);
    let url = format!("https://huggingface.co/{repo}/resolve/main/{file}");
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let mut cmd = Command::new(curl);
    cmd.args(["-fSL", "-C", "-", "-o"])
        .arg(&dest)
        .arg(&url)
        .stdin(Stdio::null());
    if let Ok(tok) = std::env::var("HF_TOKEN") {
        if !tok.trim().is_empty() {
            cmd.args(["-H", &format!("Authorization: Bearer {}", tok.trim())]);
        }
    }
    let st = cmd.status().map_err(|e| format!("curl failed: {e}"))?;
    if !st.success() {
        return Err(format!("download failed ({st}) for {url}"));
    }
    Ok(tools::show(&dest))
}

pub fn models_cmd(argv: &[String]) -> Result<String, String> {
    let hw = crate::hardware::load_cached_hardware().unwrap_or_else(crate::hardware::detect_hardware);
    let sub = argv.first().map(String::as_str).unwrap_or("recommend");
    let uncensored = argv.iter().any(|a| a == "--uncensored" || a == "--abliterated");
    match sub {
        "recommend" => {
            let recs = recommend_for_hardware(&hw, uncensored);
            let mut lines = vec![format!(
                "Hardware tier: {} ({} GB usable {}, {} recommended slots, ctx {})",
                hw.tier.as_str(),
                hw.usable_vram_gb,
                if hw.unified_memory { "unified" } else { "VRAM" },
                hw.recommended_local_slots,
                hw.recommended_ctx
            )];
            for r in recs {
                lines.push(format!(
                    "- {} [{} ~{}GB, {} instance(s)]\n  {}\n  {}",
                    r.label, r.quant, r.est_vram_gb, r.parallel_instances, r.repo_hint, r.notes
                ));
            }
            lines.push(format!("Hugging Bay MCP endpoint: {HUGGINGBAY_MCP_URL}"));
            Ok(lines.join("\n"))
        }
        "search" => {
            let query = argv.get(1).ok_or("usage: peridot models search <query> [--source hf|huggingbay|all] [--uncensored] [--fit-hw]")?;
            let source = argv
                .windows(2)
                .find(|w| w[0] == "--source")
                .map(|w| w[1].as_str())
                .unwrap_or("all");
            let fit_hw = argv.iter().any(|a| a == "--fit-hw").then_some(hw.usable_vram_gb);
            let hits = search_hub(query, source, uncensored, fit_hw)?;
            if hits.is_empty() {
                return Ok("no matching models returned (check connectivity or try --source hf)".into());
            }
            let out: Vec<Value> = hits
                .iter()
                .map(|h| {
                    obj([
                        ("source", h.source.into()),
                        ("id", h.id.as_str().into()),
                        ("downloads", Value::Int(h.downloads as i64)),
                        ("uncensored", h.uncensored.into()),
                    ])
                })
                .collect();
            Ok(pjson::dumps(&Value::Arr(out)))
        }
        "pull" => {
            let repo = argv.get(1).ok_or("usage: peridot models pull <owner/repo> <file.gguf>")?;
            let file = argv.get(2).ok_or("usage: peridot models pull <owner/repo> <file.gguf>")?;
            let dest_dir = crate::home::prdt_home().join("models");
            let path = pull_hf_file(repo, file, &dest_dir)?;
            Ok(format!("downloaded {repo}/{file} -> {path}"))
        }
        other => Err(format!("unknown models subcommand '{other}' (use: recommend, search, pull)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hf_and_huggingbay_with_uncensored_detection() {
        let hf_raw = r#"[{"id":"huihui-ai/Qwen2.5-Coder-7B-Instruct-abliterated-GGUF","downloads":12345,"tags":["gguf","abliterated"]},{"id":"Qwen/Qwen2.5-Coder-7B-GGUF","downloads":50000,"tags":["gguf"]}]"#;
        let hits = parse_hf_models_json(hf_raw).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits[0].uncensored);
        assert!(!hits[1].uncensored);

        let hb_raw = r#"{"models":[{"slug":"qwen4-35b-heretic-gguf","downloads":4200,"tags":["gguf","uncensored"]}]}"#;
        let hb_hits = parse_huggingbay_json(hb_raw).unwrap();
        assert_eq!(hb_hits.len(), 1);
        assert!(hb_hits[0].uncensored);
        assert_eq!(hb_hits[0].source, "huggingbay");
    }

    #[test]
    fn recommendations_scale_from_edge_to_cluster_ultra() {
        let edge = HardwareProfile::from_parts("android", "aarch64", 8, 4, false, vec![], vec![]);
        let tb = HardwareProfile::from_parts("linux", "x86_64", 128, 2048, false, vec![crate::hardware::GpuInfo { name: "B200x8".into(), vram_gb: 1024 }], vec![]);
        let r_edge = recommend_for_hardware(&edge, true);
        let r_tb = recommend_for_hardware(&tb, true);
        assert!(r_edge[0].est_vram_gb <= 4);
        assert!(r_tb[0].parallel_instances >= 8);
        assert!(r_tb[0].label.contains("abliterated"));
    }
}
