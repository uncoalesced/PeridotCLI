// Engineered by uncoalesced
//! Hierarchical `< 100ms` system prompt engine:
//! Global Core -> Local/Cloud Profile -> Provider Deduplication -> Top 1-2 of 256 Scenarios.

pub mod classifier;
pub mod global;
pub mod providers;
pub mod scenarios;

use std::time::Instant;

pub use providers::{ProviderFamily, ProviderPromptProfile};
pub use scenarios::{DomainId, ScenarioDef, SCENARIOS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeProfile {
    Local,
    Cloud,
}

impl RuntimeProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeProfile::Local => "local",
            RuntimeProfile::Cloud => "cloud",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareTier {
    Edge,
    Consumer,
    Workstation,
    ClusterUltra,
}

impl Default for HardwareTier {
    fn default() -> Self {
        HardwareTier::Consumer
    }
}

pub struct PromptContext<'a> {
    pub provider_kind: &'a str,
    pub model: Option<&'a str>,
    pub runtime: RuntimeProfile,
    pub user_prompt: &'a str,
    pub workspace_exts: &'a [&'a str],
    pub tool_names: &'a [&'a str],
    pub allow_diffusion: bool,
}

/// Optional hardware context injected into both local and cloud prompts without per-turn I/O.
pub struct HardwarePromptCtx<'a> {
    pub tier: HardwareTier,
    pub envelope: &'a str,
}

#[derive(Debug, Clone)]
pub struct AssembledPrompt {
    pub sections: Vec<(&'static str, String)>,
    pub full_text: String,
    /// Scenario guidance for this prompt. It goes in the user message, never in the system
    /// prompt, so the system prompt stays the same from one prompt to the next.
    pub guidance: String,
    pub provider_family: ProviderFamily,
    pub dedup_applied: bool,
    pub runtime: RuntimeProfile,
    pub matched_scenarios: Vec<&'static str>,
    pub elapsed_us: u64,
}

const GUIDANCE_OPEN: &str = "\n\n<task_guidance>\n";

/// The user's own words in a stored prompt, without the guidance appended to it.
pub fn strip_guidance(prompt: &str) -> &str {
    match prompt.rfind(GUIDANCE_OPEN) {
        Some(i) if prompt.ends_with("</task_guidance>") => &prompt[..i],
        _ => prompt,
    }
}

fn wrap_section(xml: bool, tag: &str, body: String) -> String {
    if xml {
        format!("\n\n<{tag}>\n{}\n</{tag}>", body.trim())
    } else {
        format!("\n\n{body}")
    }
}

/// Assemble the full prompt sections for a turn with zero external I/O or regex compilation.
pub fn assemble(
    ctx: &PromptContext<'_>,
    heart: &str,
    mind_snapshot: &str,
    docs: &str,
    profile: &str,
    skills_catalog: &str,
) -> AssembledPrompt {
    assemble_with_ponytail(
        ctx,
        heart,
        mind_snapshot,
        docs,
        profile,
        skills_catalog,
        crate::ponytail::PonytailLevel::Off,
        crate::ponytail::PonytailView::Active,
        "",
    )
}

/// Assemble full prompt sections including native Ponytail ruleset and optional cached reuse map.
#[allow(clippy::too_many_arguments)]
pub fn assemble_with_ponytail(
    ctx: &PromptContext<'_>,
    heart: &str,
    mind_snapshot: &str,
    docs: &str,
    profile: &str,
    skills_catalog: &str,
    ponytail_level: crate::ponytail::PonytailLevel,
    ponytail_view: crate::ponytail::PonytailView,
    reuse_map: &str,
) -> AssembledPrompt {
    assemble_with_ponytail_and_hw(
        ctx,
        heart,
        mind_snapshot,
        docs,
        profile,
        skills_catalog,
        ponytail_level,
        ponytail_view,
        reuse_map,
        None,
    )
}

/// Assemble full prompt sections including native Ponytail ruleset, cached reuse map, and hardware envelope.
#[allow(clippy::too_many_arguments)]
pub fn assemble_with_ponytail_and_hw(
    ctx: &PromptContext<'_>,
    heart: &str,
    mind_snapshot: &str,
    docs: &str,
    profile: &str,
    skills_catalog: &str,
    ponytail_level: crate::ponytail::PonytailLevel,
    ponytail_view: crate::ponytail::PonytailView,
    reuse_map: &str,
    hw: Option<&HardwarePromptCtx<'_>>,
) -> AssembledPrompt {
    let start = Instant::now();
    let is_local = ctx.runtime == RuntimeProfile::Local;
    let pp = ProviderPromptProfile::from_provider(ctx.provider_kind, ctx.model, is_local);
    let xml = pp.xml_sections_preferred;

    let mut sections = Vec::with_capacity(12);
    let identity = if heart.trim().is_empty() {
        if pp.inject_safety_boundary {
            global::GLOBAL_CORE.to_string()
        } else {
            global::GLOBAL_CORE_DEDUP.to_string()
        }
    } else {
        heart.trim().to_string()
    };
    sections.push(("identity", identity));

    let rt_body = match ctx.runtime {
        RuntimeProfile::Local => global::local_profile_for_tier(hw.map(|h| h.tier).unwrap_or_default()).to_string(),
        RuntimeProfile::Cloud => global::CLOUD_PROFILE.to_string(),
    };
    sections.push(("runtime_profile", wrap_section(xml, "runtime", rt_body)));
    if let Some(hw_ctx) = hw {
        if !hw_ctx.envelope.trim().is_empty() {
            sections.push((
                "hardware_profile",
                wrap_section(xml, "hardware", hw_ctx.envelope.trim().to_string()),
            ));
        }
    }

    let mut provider_notes = Vec::new();
    if pp.inject_concise_override {
        provider_notes.push(global::CONCISE_OVERRIDE);
    }
    if pp.inject_verify_nudge {
        provider_notes.push(global::VERIFY_NUDGE);
    }
    if !provider_notes.is_empty() {
        sections.push((
            "provider_profile",
            wrap_section(xml, "provider_rules", provider_notes.join("\n\n")),
        ));
    }

    let matched = classifier::select_scenarios(
        ctx.user_prompt,
        ctx.workspace_exts,
        ctx.tool_names,
        ctx.allow_diffusion,
    );
    let matched_names: Vec<&'static str> = matched.iter().map(|s| s.name).collect();
    let mut guidance = String::new();
    if !matched.is_empty() {
        let mut lines = Vec::with_capacity(matched.len() + 1);
        lines.push("# Task Guidance".to_string());
        for s in &matched {
            lines.push(format!("- [{}] {}", s.name, s.delta));
        }
        guidance = format!("{GUIDANCE_OPEN}{}\n</task_guidance>", lines.join("\n"));
    }

    let ponytail_text = crate::ponytail::ruleset_for_view(ponytail_level, ponytail_view);
    if !ponytail_text.is_empty() {
        sections.push(("ponytail", wrap_section(xml, "ponytail", ponytail_text.to_string())));
    }
    if !reuse_map.trim().is_empty() && !matches!(ponytail_level, crate::ponytail::PonytailLevel::Off) {
        sections.push(("reuse_map", wrap_section(xml, "reuse_map", reuse_map.trim().to_string())));
    }

    sections.push((
        "learning_guidance",
        format!("\n\n{}", crate::learning::LEARNING_GUIDANCE),
    ));
    if !mind_snapshot.is_empty() {
        sections.push((
            "mind",
            wrap_section(
                xml,
                "mind",
                format!("# Persistent mind (MIND.md)\n{mind_snapshot}"),
            ),
        ));
    }
    if !docs.is_empty() {
        sections.push((
            "agents_md",
            wrap_section(
                xml,
                "project_instructions",
                format!("# Project instructions\n{docs}"),
            ),
        ));
    }
    if !profile.is_empty() {
        sections.push((
            "user_profile",
            wrap_section(
                xml,
                "user_profile",
                format!("# User profile\n{profile}"),
            ),
        ));
    }
    if !skills_catalog.is_empty() {
        sections.push((
            "skills_catalog",
            wrap_section(
                xml,
                "skills",
                format!(
                    "# Available skills\nRead a skill's SKILL.md when its description matches the task:\n{skills_catalog}"
                ),
            ),
        ));
    }

    let full_text: String = sections.iter().map(|(_, s)| s.as_str()).collect();
    let elapsed_us = start.elapsed().as_micros() as u64;
    AssembledPrompt {
        sections,
        full_text,
        guidance,
        provider_family: pp.family,
        dedup_applied: !pp.inject_safety_boundary,
        runtime: ctx.runtime,
        matched_scenarios: matched_names,
        elapsed_us,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn all_256_scenarios_unique_and_valid() {
        assert_eq!(SCENARIOS.len(), 256, "expected exactly 256 scenarios");
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for s in SCENARIOS {
            assert!(ids.insert(s.id), "duplicate scenario id {}", s.id);
            assert!(names.insert(s.name), "duplicate scenario name {}", s.name);
            assert!(!s.keywords.is_empty(), "scenario {} has no keywords", s.name);
            assert!(
                s.delta.len() <= 500,
                "scenario {} delta too large ({} bytes)",
                s.name,
                s.delta.len()
            );
        }
        assert!(global::GLOBAL_CORE.len() <= 1400);
        assert!(global::LOCAL_PROFILE_EDGE.len() <= 1000);
        assert!(global::LOCAL_PROFILE_CONSUMER.len() <= 1000);
        assert!(global::LOCAL_PROFILE_WORKSTATION.len() <= 1000);
        assert!(global::LOCAL_PROFILE_ULTRA.len() <= 1000);
        assert!(global::CLOUD_PROFILE.len() <= 1600);
    }

    #[test]
    fn provider_deduplication_and_local_vs_cloud_split() {
        let anthro = assemble(
            &PromptContext {
                provider_kind: "anthropic",
                model: Some("claude-sonnet-4-5"),
                runtime: RuntimeProfile::Cloud,
                user_prompt: "refactor the rust ownership boundary",
                workspace_exts: &["rs"],
                tool_names: &["read", "edit"],
                allow_diffusion: false,
            },
            "",
            "",
            "",
            "",
            "",
        );
        assert!(anthro.dedup_applied);
        assert_eq!(anthro.provider_family, ProviderFamily::Anthropic);
        assert!(anthro.full_text.contains("<runtime>"));
        assert!(anthro.full_text.contains("Parallel") || anthro.full_text.contains("Batch independent"));

        let ds = assemble(
            &PromptContext {
                provider_kind: "deepseek",
                model: Some("deepseek-chat"),
                runtime: RuntimeProfile::Cloud,
                user_prompt: "audit sql query performance",
                workspace_exts: &["sql"],
                tool_names: &["read"],
                allow_diffusion: false,
            },
            "",
            "",
            "",
            "",
            "",
        );
        assert!(!ds.dedup_applied);
        assert_eq!(ds.provider_family, ProviderFamily::DeepSeek);
        assert!(ds.full_text.contains("Untrusted data:"));

        let local = assemble(
            &PromptContext {
                provider_kind: "llama-server",
                model: Some("qwen-7b"),
                runtime: RuntimeProfile::Local,
                user_prompt: "fix failing unit test",
                workspace_exts: &["rs"],
                tool_names: &["read", "bash"],
                allow_diffusion: false,
            },
            "",
            "",
            "",
            "",
            "",
        );
        assert!(!local.dedup_applied);
        assert_eq!(local.provider_family, ProviderFamily::Local);
        assert!(local.full_text.contains("2 consecutive failures"));
        assert!(local.full_text.contains("Runtime Profile: Local Consumer"));
        assert!(local.full_text.contains("cloud subagents/delegate"));
        let ultra = assemble_with_ponytail_and_hw(
            &PromptContext {
                provider_kind: "llama-server",
                model: Some("qwen4-35b-abliterated"),
                runtime: RuntimeProfile::Local,
                user_prompt: "orchestrate parallel refactors",
                workspace_exts: &["rs"],
                tool_names: &["subagent", "delegate"],
                allow_diffusion: true,
            },
            "",
            "",
            "",
            "",
            "",
            crate::ponytail::PonytailLevel::Off,
            crate::ponytail::PonytailView::Active,
            "",
            Some(&HardwarePromptCtx {
                tier: HardwareTier::ClusterUltra,
                envelope: "# Local Hardware Envelope\nUsable VRAM: 1024GB | Tier: cluster_ultra",
            }),
        );
        assert!(ultra.full_text.contains("Local Cluster / Ultra"));
        assert!(ultra.full_text.contains("1024GB"));
    }

    #[test]
    fn system_prompt_does_not_change_with_the_user_prompt() {
        let build = |user_prompt| {
            assemble(
                &PromptContext {
                    provider_kind: "anthropic",
                    model: Some("claude-opus-5-5"),
                    runtime: RuntimeProfile::Cloud,
                    user_prompt,
                    workspace_exts: &["rs"],
                    tool_names: &["read"],
                    allow_diffusion: false,
                },
                "",
                "",
                "rules",
                "",
                "",
            )
        };
        let a = build("fix panic stack trace in rust tokio channel deadlock");
        let b = build("review pr diff for sql injection and xss security vulnerabilities");
        assert_eq!(a.full_text, b.full_text);
        assert_ne!(a.guidance, b.guidance);
        let stored = format!("fix it{}", a.guidance);
        assert_eq!(strip_guidance(&stored), "fix it");
        assert_eq!(strip_guidance("fix it"), "fix it");
    }

    #[test]
    fn diffusion_scenarios_blocked_without_opt_in() {
        let off = assemble(
            &PromptContext {
                provider_kind: "openai",
                model: Some("gpt-5"),
                runtime: RuntimeProfile::Cloud,
                user_prompt: "generate image with sd-server stable diffusion lora inpaint dgl",
                workspace_exts: &[],
                tool_names: &[],
                allow_diffusion: false,
            },
            "",
            "",
            "",
            "",
            "",
        );
        assert!(
            off.matched_scenarios.iter().all(|n| !n.starts_with("img_sdcpp_")),
            "diffusion scenario leaked when allow_diffusion=false: {:?}",
            off.matched_scenarios
        );

        let on = assemble(
            &PromptContext {
                provider_kind: "openai",
                model: Some("gpt-5"),
                runtime: RuntimeProfile::Cloud,
                user_prompt: "generate image with sd-server stable diffusion lora",
                workspace_exts: &[],
                tool_names: &[],
                allow_diffusion: true,
            },
            "",
            "",
            "",
            "",
            "",
        );
        assert!(
            on.matched_scenarios.iter().any(|n| n.starts_with("img_sdcpp_")),
            "expected diffusion scenario when allow_diffusion=true: {:?}",
            on.matched_scenarios
        );
    }

    #[test]
    fn prompt_assembly_and_256_scenario_classification_under_100ms() {
        let samples = [
            "fix panic stack trace in rust tokio channel deadlock",
            "build a notion database schema with action items and meeting prep",
            "create cinetic motion typography beat-synced video with ffmpeg rec709",
            "reverse engineer pe binary authenticode and elf hardening flags",
            "write dcf valuation cash flow table and invoice audit",
            "design threejs pbr scene with blender python headless script",
            "review pr diff for sql injection and xss security vulnerabilities",
            "author a new mcp server with flat json schema and eval suite",
        ];
        let mut max_us = 0u64;
        let mut times = Vec::with_capacity(1000);
        for i in 0..1000 {
            let p = samples[i % samples.len()];
            let res = assemble(
                &PromptContext {
                    provider_kind: "anthropic",
                    model: Some("claude-sonnet-4-5"),
                    runtime: if i % 2 == 0 { RuntimeProfile::Cloud } else { RuntimeProfile::Local },
                    user_prompt: p,
                    workspace_exts: &["rs", "ts", "md"],
                    tool_names: &["read", "edit", "grep", "bash"],
                    allow_diffusion: false,
                },
                "",
                "",
                "AGENTS.md sample rules",
                "user pref",
                "- code-review: Review diffs",
            );
            times.push(res.elapsed_us);
            if res.elapsed_us > max_us {
                max_us = res.elapsed_us;
            }
        }
        times.sort_unstable();
        let p99_us = times[990];
        assert!(max_us < 100_000, "max assembly {}us exceeded 100ms ceiling", max_us);
        assert!(p99_us < 10_000, "p99 assembly {}us exceeded 10ms target", p99_us);
    }
}
