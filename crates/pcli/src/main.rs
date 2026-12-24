// Engineered by uncoalesced
//! `peridot` binary: interactive terminal UI (`peridot`), `setup`, `doctor`, `config`, `skills`, `exec`, `sessions`, `memory`.

mod acp;
mod arena;
mod engine;
mod hardware;
mod home;
mod hub;
mod media;
mod orchestrate;
mod paste;
mod plugins;
mod setup;
mod term_unix;
mod theme;
mod tips;
mod tui;
mod wire;

use pjson::{obj, Value};
use pmem::format::term_safe;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
peridot [options]              start interactive terminal UI (default)
peridot setup [model|skills|profile]
                               Hermes-style onboarding wizard (provider, API keys, skills, USER.md)
peridot config                 show active .prdt config path and values
peridot doctor                 verify .prdt layout, local engine, keys, and zero telemetry
peridot skills [list | install <owner/repo | https://github.com/...>]
peridot workspace [list | add <dir> | remove <dir>]
peridot exec [options] <prompt | ->
peridot run <graph.json | -> [--cd DIR] [--max-concurrency N] [--json]
peridot arena --models <spec1;spec2> [--cd DIR] [--allow-dirty] [--apply] [--timeout-s N] [--max-turns N] [--json] <prompt | ->
peridot verify [--strict] [--json] [--cd DIR]
peridot sessions
peridot trace <id> [--timeline] [--export [file|-]] [--json]
peridot memory [--help] [init|index|recall|focus|query|trace|record|ingest|build|compact|live|status|verify|export|import]

  --provider P     llama-server | strata-poly | nim | anthropic | openai | gemini | a [providers.P] name
  --model M        model id (defaults: claude-opus-5-5, gpt-6.2-astra, gemini-4-hydrogen, nvidia/nemotron-3.5-lightning-30b-a3b)
  --base-url U     engine URL (local: http://127.0.0.1:PORT)
  --mode M         read-only | workspace-write | yolo   (default workspace-write)
  --plan           same as --mode read-only
  --cd DIR         primary workspace root (default: current folder)
  --add-dir DIR    attach additional workspace folder (repeatable; up to 32 folders)
  --resume ID      continue session ID; ID@eN branches from entry eN
  --max-turns N    default 20
  --max-tokens N   default 16000
  --no-delegate    disable subagent/local_model delegation tools (exec)
  --verify         run verification gate before completing turns (exec and tui)
  --json           print JSONL events instead of the final text (exec/verify/run)

Cloud keys come from NVIDIA_API_KEY (or NIM_API_KEY), ANTHROPIC_API_KEY, OPENAI_API_KEY, GEMINI_API_KEY (or a provider's env_key).
Home: ~/.prdt (%USERPROFILE%\\.prdt on Windows, or PERIDOT_HOME). Config: <prdt_home>/config.toml (or PERIDOT_CLI_CONFIG):
  [cloud]    enabled = true
  [defaults] provider = \"...\"  model = \"...\"  base_url = \"...\"  mode = \"...\"  scratch_dir = \"...\"  data_dir = \"...\"
  [engine]   bin = \"...\"  model = \"...\"  base_url = \"http://127.0.0.1:8080\"  ctx_size = 8192  ngl = 99
  [ui]       theme = \"peridot\"   reduced_motion = false   blink = true
  [workspace] folders = \"dir1;dir2\"  (attached multi-folder workspaces, up to 32)
  [tools]    extra = true        (ls, find, plan)
             protect_secrets = true  (.env, *.pem, id_rsa... need approval; grep skips them)
  [agent]    agents_md = true    (AGENTS.md from the project root down)
             skills = true       (skills/*/SKILL.md + <prdt_home>/skills)
  [learning] write_approval = true (approve persona_memory and skill_manage writes)
  [sessions] enabled = true      (JSONL files in <data_dir>/sessions)
  [trace]    enabled = false     redact = true  (JSONL flight traces in <data_dir>/traces)
  [memory]   enabled = true      (default_budget = 1600, small_bypass_tokens = 6000)
  [verify]   enabled = false     (repair_budget = 2, commands = \"c1;c2\", allow_auto = false, timeout_s = 120)
  [providers.NAME] kind = \"openai\"  base_url = \"https://...\"  env_key = \"MYPROXY_API_KEY\"  model = \"...\"
Accessibility env vars: NO_COLOR=1 (or TERM=dumb), PERIDOT_NO_BLINK=1, REDUCE_MOTION=1.
In exec, anything that needs approval is denied.";

const MEMORY_USAGE: &str = "\
peridot memory [--cd DIR] <subcommand> [options]

Subcommands:
  init [--write-agents-md] [--write-skill DIR]   Initialize .peridot/memory, index files & co-change graph
  index [--dirty] [--json]                       Re-index repo symbols, edges, and BM25 index
  recall [--path P] [--topic T] [--query Q] [--section S] [--budget N] [--json]
                                                 Tier 0 router (no filters) or Tier 1 RRF recall
  focus <path|symbol> [--budget N] [--json]      Recall indexed symbols & memory focused on target
  query <text> [--budget N] [--json]             Search memory and indexed symbols via BM25 + RRF
  trace <id> [--json]                            Show full fact or .pmd module by ID
  record --title T --body B [--kind K] [--rationale R] [--anchor P]... [--supersedes ID]
                                                 Append verified fact and update BM25 index
  ingest <file | ->                              Import JSONL facts and update BM25 index
  build                                          Re-index dirty files, mine sessions, update AGENTS.md
  compact [--dry-run] [--json]                   Deduplicate facts, archive missing-anchor facts, prune edges
  live [git-status|git-log|tree]                 Show live git/tree snapshot
  status [--json]                                Show module and fact freshness summary
  verify [--json]                                Verify freshness of all modules and facts
  export [file | -]                              Export facts as JSONL
  import <file | ->                              Import JSONL facts and update BM25 index";

fn strip_unquoted_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (i, b) in line.as_bytes().iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if *b == b'\\' && in_quotes {
            escaped = true;
            continue;
        }
        if *b == b'"' {
            in_quotes = !in_quotes;
        } else if *b == b'#' && !in_quotes {
            return &line[..i];
        }
    }
    line
}

fn unescape_toml_val(raw: &str) -> String {
    let t = raw.trim();
    let Some(inner) = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return t.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Minimal `[section] key = value` reader; values may be quoted. Keys come back as "section.key".
fn parse_config(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut section = String::new();
    // Notepad and PowerShell 5 may save UTF-8 with a BOM.
    for raw_line in text.trim_start_matches('\u{feff}').lines() {
        let line = strip_unquoted_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s.trim().to_string();
        } else if let Some((k, v)) = line.split_once('=') {
            out.insert(format!("{section}.{}", k.trim()), unescape_toml_val(v));
        }
    }
    out
}

pub(crate) fn load_config() -> BTreeMap<String, String> {
    std::fs::read_to_string(home::read_config_path())
        .map(|t| parse_config(&t))
        .unwrap_or_default()
}

pub(crate) struct ProviderSpec {
    pub name: String,
    pub kind: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub env_key: Option<String>,
}

pub(crate) fn resolve_provider_spec(
    cfg: &BTreeMap<String, String>,
    provider_arg: Option<String>,
    model_arg: Option<String>,
    base_url_arg: Option<String>,
) -> ProviderSpec {
    let get = |k: &str| cfg.get(k).cloned();
    let name = provider_arg
        .or_else(|| get("defaults.provider"))
        .unwrap_or_else(|| "llama-server".into());
    let named = |k: &str| get(&format!("providers.{name}.{k}"));
    let (kind, env_key) = match named("kind") {
        Some(kind) => (kind, named("env_key")),
        None => (name.clone(), None),
    };
    let model = model_arg.or_else(|| named("model")).or_else(|| get("defaults.model"));
    let base_url = base_url_arg
        .or_else(|| named("base_url"))
        .or_else(|| get("defaults.base_url"));
    ProviderSpec {
        name,
        kind,
        model,
        base_url,
        env_key,
    }
}

pub(crate) fn configured_extra_dirs(cfg: &BTreeMap<String, String>) -> Vec<PathBuf> {
    cfg.get("workspace.folders")
        .map(|s| {
            s.split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) struct TuiOpts {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub mode: Option<String>,
    pub cd: Option<String>,
    pub extra_dirs: Vec<String>,
    pub resume: Option<String>,
    pub max_turns: usize,
    pub max_tokens: i64,
    pub verify: bool,
}

impl Default for TuiOpts {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            base_url: None,
            mode: None,
            cd: None,
            extra_dirs: Vec::new(),
            resume: None,
            max_turns: 20,
            max_tokens: llm::defaults::MAX_TOKENS,
            verify: false,
        }
    }
}

fn parse_tui_opts(argv: &[String]) -> Result<TuiOpts, String> {
    let mut o = TuiOpts::default();
    let mut it = argv.iter();
    while let Some(x) = it.next() {
        let mut val = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
        match x.as_str() {
            "--provider" => o.provider = Some(val(x)?),
            "--model" => o.model = Some(val(x)?),
            "--base-url" => o.base_url = Some(val(x)?),
            "--mode" => {
                let m = val(x)?;
                if o.mode.as_deref() == Some("read-only") && m != "read-only" {
                    return Err("--plan means --mode read-only; drop the other --mode".into());
                }
                o.mode = Some(m);
            }
            "--cd" => o.cd = Some(val(x)?),
            "--add-dir" => o.extra_dirs.push(val(x)?),
            "--resume" => o.resume = Some(val(x)?),
            "--plan" => {
                if o.mode.as_deref().is_some_and(|m| m != "read-only") {
                    return Err("--plan means --mode read-only; drop the other --mode".into());
                }
                o.mode = Some("read-only".into());
            }
            "--max-turns" => o.max_turns = val(x)?.parse().map_err(|_| "--max-turns needs a number")?,
            "--max-tokens" => o.max_tokens = val(x)?.parse().map_err(|_| "--max-tokens needs a number")?,
            "--verify" => o.verify = true,
            s => return Err(format!("unknown option {s}")),
        }
    }
    Ok(o)
}

#[derive(Debug, Default, PartialEq)]
struct Args {
    provider: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    mode: Option<String>,
    cd: Option<String>,
    extra_dirs: Vec<String>,
    resume: Option<String>,
    max_turns: usize,
    max_tokens: i64,
    pub no_delegate: bool,
    pub ponytail: Option<String>,
    verify: bool,
    json: bool,
    prompt: String,
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut a = Args { max_turns: 20, max_tokens: llm::defaults::MAX_TOKENS, ..Default::default() };
    let mut words = Vec::new();
    let mut it = argv.iter();
    while let Some(x) = it.next() {
        let mut val = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
        match x.as_str() {
            "--provider" => a.provider = Some(val(x)?),
            "--model" => a.model = Some(val(x)?),
            "--base-url" => a.base_url = Some(val(x)?),
            "--mode" => {
                let m = val(x)?;
                if a.mode.as_deref() == Some("read-only") && m != "read-only" {
                    return Err("--plan means --mode read-only; drop the other --mode".into());
                }
                a.mode = Some(m);
            }
            "--cd" => a.cd = Some(val(x)?),
            "--add-dir" => a.extra_dirs.push(val(x)?),
            "--resume" => a.resume = Some(val(x)?),
            "--plan" => {
                if a.mode.as_deref().is_some_and(|m| m != "read-only") {
                    return Err("--plan means --mode read-only; drop the other --mode".into());
                }
                a.mode = Some("read-only".into());
            }
            "--max-turns" => a.max_turns = val(x)?.parse().map_err(|_| "--max-turns needs a number")?,
            "--max-tokens" => a.max_tokens = val(x)?.parse().map_err(|_| "--max-tokens needs a number")?,
            "--no-delegate" => a.no_delegate = true,
            "--ponytail" => a.ponytail = Some(val(x)?),
            "--verify" => a.verify = true,
            "--json" => a.json = true,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => words.push(s.to_string()),
        }
    }
    a.prompt = words.join(" ");
    if a.prompt.trim().is_empty() {
        return Err("missing prompt".into());
    }
    Ok(a)
}

fn event_json(e: &agent::Event) -> Value {
    match e {
        agent::Event::ToolCall { name, args } => obj([("type", "tool_call".into()), ("name", name.as_str().into()), ("args", args.as_str().into())]),
        agent::Event::ToolResult { name, ok, content } => obj([
            ("type", "tool_result".into()),
            ("name", name.as_str().into()),
            ("ok", (*ok).into()),
            ("content", content.as_str().into()),
        ]),
        agent::Event::Fallback { from, to, reason } => obj([
            ("type", "fallback".into()),
            ("from", from.as_str().into()),
            ("to", to.as_str().into()),
            ("reason", reason.as_str().into()),
        ]),
        agent::Event::Usage { turn, input, output, cached_input, cache_write } => {
            let mut v = obj([
                ("type", "usage".into()),
                ("turn", Value::Int(*turn as i64)),
                ("input", Value::Int(*input as i64)),
                ("output", Value::Int(*output as i64)),
            ]);
            if let Some(c) = cached_input {
                v.set("cached_input", Value::Int(*c as i64));
            }
            if let Some(c) = cache_write {
                v.set("cache_write", Value::Int(*c as i64));
            }
            v
        }
        agent::Event::Verify { state, checks } => obj([
            ("type", "verify".into()),
            ("state", state.as_str().into()),
            ("checks", agent::verify::checks_json(checks)),
        ]),
        agent::Event::Final(t) => obj([("type", "final".into()), ("text", t.as_str().into())]),
    }
}

pub(crate) fn build_tool_specs(
    cfg: &BTreeMap<String, String>,
    active_name: &str,
    active_kind: &str,
    active_model: Option<&str>,
) -> Vec<llm::ToolSpec> {
    let extra = cfg.get("tools.extra").map(|v| v != "false").unwrap_or(true);
    let is_local = engine::is_local_kind(active_kind);
    let has_delegate = engine::has_distinct_delegate_role(cfg, active_name, active_kind, active_model);
    let cloud_on = cfg.get("cloud.enabled").map(|v| v != "false").unwrap_or(true);
    let has_multi_local = engine::resolve_parallel_slots(cfg) > 1
        || !engine::parse_local_instances(cfg).is_empty();
    let mut list = agent::tool_specs(extra);
    if is_local {
        list.retain(|t| t.name != "local_model");
        if !cloud_on && !has_multi_local {
            list.retain(|t| t.name != "subagent");
        }
    }
    if orchestrate::current_subagent_depth() >= 1 {
        list.retain(|t| t.name != "subagent");
    }
    if !has_delegate && !(is_local && cloud_on) {
        list.retain(|t| t.name != "delegate");
    }
    if !tools::media::diffusion_enabled(cfg) {
        list.retain(|t| {
            !matches!(
                t.name.as_str(),
                "media_generate_image"
                    | "media_edit_image"
                    | "media_generate_video"
                    | "media_job_status"
                    | "media_list_models"
            )
        });
    }
    if !tools::wire::wire_enabled(cfg) {
        list.retain(|t| {
            !matches!(t.name.as_str(), "wire_search" | "wire_read" | "wire_cite" | "wire_run" | "wire_feed")
        });
    }
    list.retain(|t| t.name != "discover_tools");
    list
}

pub(crate) fn build_exec_tool_specs(
    cfg: &BTreeMap<String, String>,
    active_name: &str,
    active_kind: &str,
    active_model: Option<&str>,
    no_delegate: bool,
) -> Vec<llm::ToolSpec> {
    let mut list = build_tool_specs(cfg, active_name, active_kind, active_model);
    if no_delegate {
        list.retain(|t| t.name != "local_model" && t.name != "delegate" && t.name != "subagent");
    }
    list
}

pub(crate) fn init_mcp_manager(
    cfg: &BTreeMap<String, String>,
    root: &Path,
    secret_vars: &[String],
) -> Result<Option<std::rc::Rc<tools::mcp::McpManager>>, String> {
    let mut configs = tools::mcp::configs_from_map(cfg)?;
    let mut seen: std::collections::BTreeSet<String> =
        configs.iter().map(|c| c.name.clone()).collect();
    for p_mcp in plugins::enabled_mcp_configs(&home::plugins_dir(), cfg) {
        if !seen.insert(p_mcp.name.clone()) {
            return Err(format!(
                "duplicate MCP server '{}' configured in both config and plugin",
                p_mcp.name
            ));
        }
        configs.push(p_mcp);
    }
    if configs.is_empty() {
        return Ok(None);
    }
    let mgr = tools::mcp::McpManager::from_configs(configs, root, secret_vars)?;
    Ok(Some(std::rc::Rc::new(mgr)))
}

pub(crate) fn collect_workspace_exts(root: &Path) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    let mut budget = 64usize;
    for dir in [root.to_path_buf(), root.join("src")] {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        for entry in rd.flatten() {
            if budget == 0 {
                break;
            }
            budget -= 1;
            let p = entry.path();
            if p.is_file() {
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    let lower = ext.to_ascii_lowercase();
                    if !lower.is_empty() && lower.len() <= 8 {
                        set.insert(lower);
                    }
                }
            }
        }
    }
    set.into_iter().collect()
}

pub(crate) fn discover_skills(root: &Path, cfg: &BTreeMap<String, String>) -> Vec<agent::skills::SkillMeta> {
    let mut extras = vec![home::skills_dir()];
    extras.extend(plugins::enabled_skills_dirs(&home::plugins_dir(), cfg));
    agent::skills::discover_with_extras(root, &extras)
}

pub(crate) fn mcp_tool_specs(mgr: Option<&std::rc::Rc<tools::mcp::McpManager>>) -> Vec<llm::ToolSpec> {
    let Some(mgr) = mgr else {
        return Vec::new();
    };
    let all: Vec<llm::ToolSpec> = mgr
        .tools()
        .into_iter()
        .map(|t| llm::ToolSpec {
            name: t.exposed_name.clone(),
            description: t.description.clone(),
            parameters: t.parameters.clone(),
        })
        .collect();
    if all.len() > tools::rea::PROGRESSIVE_MCP_THRESHOLD {
        // Expose a compact hot slice + discover_tools instead of dumping >12 schemas.
        let mut slice: Vec<llm::ToolSpec> = all.into_iter().take(6).collect();
        slice.push(llm::ToolSpec {
            name: "discover_tools".into(),
            description: "Search extended MCP tools when more than 12 external tools are connected.".into(),
            parameters: obj([
                ("type", "object".into()),
                ("properties", obj([("query", obj([("type", "string".into()), ("description", "Keywords".into())]))])),
                ("required", Value::Arr(vec!["query".into()])),
            ]),
        });
        slice
    } else {
        all
    }
}

pub(crate) fn wire_ctx_handlers(
    ctx: &mut tools::Ctx,
    cfg: &BTreeMap<String, String>,
    mem_cfg: &pmem::MemoryConfig,
    enable_local_delegate: bool,
    enable_role_delegate: bool,
    shared_local_engine: Option<std::rc::Rc<std::cell::RefCell<Option<engine::RunningEngine>>>>,
    on_delegate_fallback: Option<Box<dyn Fn(&str, &str, &str)>>,
    mcp_manager: Option<std::rc::Rc<tools::mcp::McpManager>>,
) {
    if tools::media::diffusion_enabled(cfg) {
        let client = std::rc::Rc::new(tools::media::SdCppClient::from_config(cfg));
        let root_m = ctx.root.clone();
        ctx.media_handler = Some(Box::new(move |tool_name, args| match tool_name {
            "media_generate_image" => {
                let prompt = args.get("prompt").and_then(|v| v.as_str()).ok_or("missing 'prompt'")?;
                let size = args.get("size").and_then(|v| v.as_str()).unwrap_or("512x512");
                let out_s = args.get("out_path").and_then(|v| v.as_str()).ok_or("missing 'out_path'")?;
                let out_p = tools::resolve_normalized(&root_m.join(out_s))?;
                if !out_p.starts_with(&root_m) {
                    return Err("out_path escapes workspace root".into());
                }
                if args.get("async").map(|b| b.truthy()).unwrap_or(false) {
                    let val = client.img_gen(args)?;
                    Ok(pjson::dumps(&val))
                } else {
                    let val = client.generate_image(prompt, size, &out_p)?;
                    Ok(pjson::dumps(&val))
                }
            }
            "media_edit_image" => {
                let out_s = args.get("out_path").and_then(|v| v.as_str()).ok_or("missing 'out_path'")?;
                let out_p = tools::resolve_normalized(&root_m.join(out_s))?;
                if !out_p.starts_with(&root_m) {
                    return Err("out_path escapes workspace root".into());
                }
                let val = client.edit_image(args, Some(&out_p))?;
                Ok(pjson::dumps(&val))
            }
            "media_generate_video" => {
                let val = client.submit_video_job(args)?;
                Ok(pjson::dumps(&val))
            }
            "media_job_status" => {
                let job_id = args.get("job_id").and_then(|v| v.as_str()).ok_or("missing 'job_id'")?;
                let val = if args.get("cancel").map(|b| b.truthy()).unwrap_or(false) {
                    client.cancel_job(job_id)?
                } else {
                    client.get_job(job_id)?
                };
                Ok(pjson::dumps(&val))
            }
            "media_list_models" => {
                let recipes = client.list_recipes().unwrap_or(Value::Null);
                let files = client.list_model_files().unwrap_or(Value::Null);
                let status = client.models_status().unwrap_or(Value::Null);
                Ok(pjson::dumps(&obj([
                    ("status", status),
                    ("recipes", recipes),
                    ("files", files),
                ])))
            }
            _ => Err(format!("unknown media tool '{tool_name}'")),
        }));
    }
    if tools::wire::wire_enabled(cfg) {
        let allow_priv = cfg
            .get("wire.allow_private")
            .map(|v| v.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let default_max_tok = hardware::load_cached_hardware()
            .map(|h| match h.tier {
                hardware::HardwareTier::Edge => 800,
                hardware::HardwareTier::Consumer => 1600,
                _ => 3000,
            })
            .unwrap_or(1600);
        ctx.wire_handler = Some(Box::new(move |tool_name, args| match tool_name {
            "wire_search" => {
                let q = args.get("query").and_then(|v| v.as_str()).ok_or("missing 'query'")?;
                let limit = args.get("limit").and_then(|v| v.as_int()).unwrap_or(6).clamp(1, 20) as usize;
                let hits = tools::wire::wire_search(q, limit, allow_priv)?;
                let arr: Vec<Value> = hits
                    .into_iter()
                    .map(|h| {
                        obj([
                            ("url", h.url.into()),
                            ("title", h.title.into()),
                            ("source", h.source.into()),
                            ("snippet", h.snippet.into()),
                            ("score", Value::Float(h.score)),
                        ])
                    })
                    .collect();
                Ok(pjson::dumps(&Value::Arr(arr)))
            }
            "wire_read" => {
                let u = args.get("url").and_then(|v| v.as_str()).ok_or("missing 'url'")?;
                let q = args.get("query").and_then(|v| v.as_str());
                let max_tok = args.get("max_tokens").and_then(|v| v.as_int()).unwrap_or(default_max_tok as i64).clamp(200, 8000) as usize;
                tools::wire::wire_read_url(u, q, max_tok, allow_priv)
            }
            "wire_cite" => {
                let t = args.get("text").and_then(|v| v.as_str()).ok_or("missing 'text'")?;
                Ok(pjson::dumps(&tools::wire::wire_cite_text(t, allow_priv)))
            }
            "wire_feed" => {
                let p = args.get("platform").and_then(|v| v.as_str()).ok_or("missing 'platform'")?;
                let t = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
                let limit = args.get("limit").and_then(|v| v.as_int()).unwrap_or(8).clamp(1, 30) as usize;
                let hits = tools::wire::wire_feed(p, t, limit, allow_priv)?;
                let arr: Vec<Value> = hits
                    .into_iter()
                    .map(|h| {
                        obj([
                            ("url", h.url.into()),
                            ("title", h.title.into()),
                            ("source", h.source.into()),
                            ("snippet", h.snippet.into()),
                            ("score", Value::Float(h.score)),
                        ])
                    })
                    .collect();
                Ok(pjson::dumps(&Value::Arr(arr)))
            }
            "wire_run" => {
                let steps = args.get("steps").and_then(|v| v.as_arr()).ok_or("missing 'steps' array")?;
                let res = tools::wire::wire_run_steps(steps, default_max_tok, allow_priv)?;
                Ok(pjson::dumps(&res))
            }
            _ => Err(format!("unknown wire tool '{tool_name}'")),
        }));
    }
    let on = |k: &str| cfg.get(k).map(|v| v != "false").unwrap_or(true);
    ctx.secret_vars.extend(custom_env_keys(cfg));
    ctx.protect_secrets = on("tools.protect_secrets");
    ctx.hooks = tools::hooks::parse_hooks(cfg);
    if let Some(ref mgr) = mcp_manager {
        let mgr_d = std::rc::Rc::clone(mgr);
        ctx.discover_tools_handler = Some(Box::new(move |query| {
            let entries: Vec<(String, String)> = mgr_d
                .tools()
                .into_iter()
                .map(|t| (t.exposed_name.clone(), t.description.clone()))
                .collect();
            let refs: Vec<(&str, &str)> = entries
                .iter()
                .map(|(n, d)| (n.as_str(), d.as_str()))
                .collect();
            let hits = tools::rea::discover_tools(query, &refs, 10);
            Ok(pjson::dumps(&Value::Arr(hits)))
        }));
    }
    let cloud_on = cfg.get("cloud.enabled").map(|v| v != "false").unwrap_or(true);
    let allow_subagents = (enable_local_delegate || enable_role_delegate || cloud_on)
        && orchestrate::current_subagent_depth() < 1;
    if allow_subagents {
        let sub_root = ctx.root.clone();
        let sub_cfg = cfg.clone();
        let sub_scratch = ctx.scratch.clone();
        ctx.subagent_handler = Some(Box::new(move |args| {
            let prompt = args.get("prompt").and_then(|v| v.as_str()).ok_or("missing 'prompt'")?;
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("read-only");
            let provider = args.get("provider").and_then(|v| v.as_str()).map(str::to_string);
            let model = args.get("model").and_then(|v| v.as_str()).map(str::to_string);
            if mode == "worktree" {
                let val = orchestrate::run_worktree_subagent(&sub_root, prompt, &sub_cfg, &sub_scratch, None)?;
                Ok(pjson::dumps(&val))
            } else {
                let graph = orchestrate::TaskGraph {
                    tasks: vec![orchestrate::TaskNode {
                        id: "sub1".into(),
                        role: "worker".into(),
                        prompt: prompt.to_string(),
                        deps: Vec::new(),
                        provider,
                        model,
                        base_url: None,
                        max_turns: 8,
                        max_tokens: None,
                        timeout_s: 120,
                        required_keys: Vec::new(),
                    }],
                };
                let res = orchestrate::run_graph(&graph, &sub_root, &sub_cfg, 1, None)?;
                Ok(pjson::dumps(&res.to_json()))
            }
        }));
    }
    if mem_cfg.enabled {
        let mem_root = ctx.root.clone();
        let mem_sessions = data_dir(cfg).join("sessions");
        let mem_cfg_cloned = mem_cfg.clone();
        ctx.memory_handler = Some(Box::new(move |tool_name, args| match tool_name {
            "recall" => {
                let path = args.get("path").and_then(|v| v.as_str());
                let topic = args.get("topic").and_then(|v| v.as_str());
                let query = args.get("query").and_then(|v| v.as_str());
                let section = args.get("section").and_then(|v| v.as_str());
                let budget = args.get("budget").and_then(|v| v.as_int()).and_then(|n| usize::try_from(n).ok());
                pmem::recall(&mem_root, &mem_cfg_cloned, path, topic, query, section, budget, false)
            }
            "memory_write" => {
                let id = args.get("id").and_then(|v| v.as_str()).ok_or("missing 'id'")?;
                let topic = args.get("topic").and_then(|v| v.as_str()).ok_or("missing 'topic'")?;
                let content = args.get("content").and_then(|v| v.as_str()).ok_or("missing 'content'")?;
                let covers: Vec<String> = args
                    .get("covers")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                pmem::write_pmd_module(&mem_root, Some(&mem_sessions), id, topic, covers, "cli", content, 0)
            }
            _ => Err(format!("unknown memory tool '{tool_name}'")),
        }));
    }
    if enable_local_delegate || enable_role_delegate {
        let holder = shared_local_engine.unwrap_or_else(|| std::rc::Rc::new(std::cell::RefCell::new(None)));
        if enable_local_delegate {
            ctx.local_model_handler = Some(engine::build_local_model_handler(
                cfg.clone(),
                ctx.root.clone(),
                std::rc::Rc::clone(&holder),
            ));
        }
        ctx.delegate_handler = Some(engine::build_delegate_handler(
            cfg.clone(),
            ctx.root.clone(),
            on("cloud.enabled"),
            holder,
            on_delegate_fallback,
        ));
    }
    ctx.learning_write_approval = on("learning.write_approval");
    let learn_home = home::prdt_home();
    let learn_skills = home::skills_dir();
    let learn_sessions = data_dir(cfg).join("sessions");
    ctx.learning_handler = Some(Box::new(move |tool_name, args| match tool_name {
        "persona_memory" => {
            let action = args.get("action").and_then(|v| v.as_str()).ok_or("missing 'action'")?;
            let target = args.get("target").and_then(|v| v.as_str()).ok_or("missing 'target'")?;
            let content = args.get("content").and_then(|v| v.as_str());
            let old_text = args.get("old_text").and_then(|v| v.as_str());
            agent::learning::PersonaStore::from_prdt_home(&learn_home).mutate(target, action, content, old_text)
        }
        "skill_manage" => {
            let action = args.get("action").and_then(|v| v.as_str()).ok_or("missing 'action'")?;
            let name = args.get("name").and_then(|v| v.as_str()).ok_or("missing 'name'")?;
            let content = args.get("content").and_then(|v| v.as_str());
            let old_text = args.get("old_text").and_then(|v| v.as_str());
            let file_path = args.get("file_path").and_then(|v| v.as_str());
            agent::learning::manage_skill(&learn_skills, action, name, content, old_text, file_path)
        }
        "session_search" => {
            let query = args.get("query").and_then(|v| v.as_str()).ok_or("missing 'query'")?;
            let limit = args.get("limit").and_then(|v| v.as_int()).and_then(|n| usize::try_from(n).ok()).unwrap_or(5);
            agent::learning::search_sessions(&learn_sessions, query, limit)
        }
        _ => Err(format!("unknown learning tool '{tool_name}'")),
    }));
    if let Some(mgr) = mcp_manager {
        ctx.mcp_policies = mgr.policies();
        ctx.mcp_handler = Some(Box::new(move |tool_name, args| mgr.call_tool(tool_name, args)));
    }
}

fn exec(argv: &[String]) -> Result<(), (bool, String)> {
    let mut a = parse_args(argv).map_err(|e| (false, format!("{e}\n\n{USAGE}")))?;
    let json = a.json;
    let fail = |m: String| (json, m);
    if a.prompt == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| fail(e.to_string()))?;
        a.prompt = s;
    }
    let cfg = load_config();
    let get = |k: &str| cfg.get(k).cloned();
    let on = |k: &str| get(k).map(|v| v != "false").unwrap_or(true);

    let spec = resolve_provider_spec(&cfg, a.provider, a.model, a.base_url);
    let mode: tools::Mode = a.mode.or(get("defaults.mode")).unwrap_or_else(|| "workspace-write".into()).parse().map_err(fail)?;
    let root = a.cd.map(PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let scratch = get("defaults.scratch_dir")
        .or_else(|| std::env::var("PERIDOT_CLI_SCRATCH").ok())
        .map(PathBuf::from)
        .unwrap_or_else(home::tmp_dir);

    // Pre-flight provider + local engine BEFORE creating any session file (Audit #7).
    let provider = llm::provider(
        &spec.kind,
        spec.model.as_deref(),
        spec.base_url.as_deref(),
        on("cloud.enabled"),
        spec.env_key.as_deref(),
    )
    .map_err(|e| fail(e.to_string()))?;

    let mut ctx = tools::Ctx::new(&root, mode, scratch, Box::new(|_| false)).map_err(fail)?;
    for dir in configured_extra_dirs(&cfg).into_iter().chain(a.extra_dirs.iter().map(PathBuf::from)) {
        ctx.add_root(&dir).map_err(fail)?;
    }
    let is_local = engine::is_local_kind(&spec.kind);
    let _running_engine = if is_local {
        let local_url = spec
            .base_url
            .clone()
            .unwrap_or_else(|| llm::defaults::LOCAL_URL.to_string());
        Some(
            engine::ensure_local_engine(&local_url, &cfg, &ctx.root, &mut |msg| {
                if !json {
                    eprintln!("[engine] {}", term_safe(msg));
                }
            })
            .map_err(fail)?,
        )
    } else {
        None
    };

    let mem_cfg = load_memory_config(&cfg);
    let subagent_depth = orchestrate::current_subagent_depth();
    let disable_delegation = a.no_delegate || subagent_depth >= 1;
    let has_delegate = engine::has_distinct_delegate_role(&cfg, &spec.name, &spec.kind, spec.model.as_deref());
    let enable_local_delegate = !is_local && !disable_delegation;
    let enable_role_delegate = has_delegate && !disable_delegation;

    if let Some(rest) = a.prompt.trim().strip_prefix("/memory") {
        let target = rest.trim();
        let scope = if target.is_empty() { "the dirty communities in this repo".to_string() } else { format!("path '{target}'") };
        a.prompt = format!(
            "Update project memory for {scope}: inspect the relevant files, check existing memory via `recall`, and write concise verified `.pmd` modules with exact `file:line` pointers using `memory_write`."
        );
    }

    let docs = if on("agent.agents_md") { agent::project_docs_multi(&ctx.roots) } else { String::new() };
    let heart = agent::learning::load_heart(Some(&home::prdt_home()));
    let mind_snap = agent::learning::PersonaStore::from_prdt_home(&home::prdt_home()).load_mind_snapshot();
    let profile = agent::user_profile(&ctx.root, Some(&home::prdt_home()));
    let skills_cat = if on("agent.skills") {
        let skills = discover_skills(&ctx.root, &cfg);
        agent::skills::format_catalog(&skills, is_local)
    } else {
        String::new()
    };

    let sessions = on("sessions.enabled").then(|| data_dir(&cfg).join("sessions"));
    let (mut session, history) = match (&sessions, &a.resume) {
        (None, Some(_)) => return Err(fail("--resume needs [sessions] enabled = true".into())),
        (None, None) => (None, Vec::new()),
        (Some(dir), Some(s_spec)) => {
            let (s, h) = agent::session::Session::open(dir, s_spec, &spec.kind).map_err(fail)?;
            (Some(s), h)
        }
        (Some(dir), None) => (
            Some(agent::session::Session::create(dir, &spec.kind, spec.model.as_deref().unwrap_or(""), &ctx.root).map_err(fail)?),
            Vec::new(),
        ),
    };
    let mut mcp_secret_vars = ctx.secret_vars.clone();
    mcp_secret_vars.extend(custom_env_keys(&cfg));
    let mcp_mgr = init_mcp_manager(&cfg, &ctx.root, &mcp_secret_vars).map_err(fail)?;
    let mut tools_list = build_exec_tool_specs(&cfg, &spec.name, &spec.kind, spec.model.as_deref(), disable_delegation);
    tools_list.extend(mcp_tool_specs(mcp_mgr.as_ref()));
    let eff_overrides = llm::effort::overrides_from_config(&cfg);
    let eff_profile = llm::effort::resolve_effort_profile(&spec.kind, spec.model.as_deref().unwrap_or(""), None, &eff_overrides);
    let req_effort = get("defaults.effort")
        .and_then(|s| {
            eff_profile
                .levels
                .iter()
                .find(|l| l.eq_ignore_ascii_case(s.as_str()))
                .cloned()
        })
        .unwrap_or_else(|| eff_profile.default_level.clone());
    let req_thinking = llm::effort::thinking_enabled(&req_effort, eff_profile.supports_thinking);

    let trace_cfg = agent::trace::TraceConfig::from_config(&cfg);
    let (trace_rec, trace_meta) = if trace_cfg.enabled {
        let run_id = session
            .as_ref()
            .map(|s| s.id.clone())
            .unwrap_or_else(agent::session::mint_id);
        let meta = agent::trace::TraceMeta {
            provider: spec.kind.clone(),
            model: spec.model.clone().unwrap_or_default(),
            effort: Some(req_effort.clone()),
            parent_run_id: None,
        };
        let mut trace_secrets = ctx.secret_vars.clone();
        trace_secrets.extend(custom_env_keys(&cfg));
        let rec = std::rc::Rc::new(
            agent::trace::TraceRecorder::new(
                &agent::trace::traces_dir(&data_dir(&cfg)),
                &run_id,
                meta.clone(),
                trace_cfg.redact,
                trace_secrets,
            )
            .map_err(fail)?,
        );
        let hook_rec = std::rc::Rc::clone(&rec);
        ctx.decision_hook = Some(Box::new(move |tool, _what, outcome| {
            hook_rec.push_decision(tool, outcome);
        }));
        (Some(rec), Some(meta))
    } else {
        (None, None)
    };

    let fb_trace = trace_rec.as_ref().map(std::rc::Rc::clone);
    let on_delegate_fallback: Option<Box<dyn Fn(&str, &str, &str)>> = if json || fb_trace.is_some() {
        Some(Box::new(move |from, to, reason| {
            if let Some(ref tr) = fb_trace {
                tr.record_fallback(from, to, reason);
            }
            if json {
                let ev = agent::Event::Fallback {
                    from: from.to_string(),
                    to: to.to_string(),
                    reason: reason.to_string(),
                };
                println!("{}", pjson::dumps(&event_json(&ev)));
            } else {
                eprintln!("[fallback] {} -> {} ({})", term_safe(from), term_safe(to), term_safe(reason));
            }
        }))
    } else {
        None
    };
    wire_ctx_handlers(
        &mut ctx,
        &cfg,
        &mem_cfg,
        enable_local_delegate,
        enable_role_delegate,
        None,
        on_delegate_fallback,
        mcp_mgr,
    );

    let mut save_err: Option<String> = None;
    let mut save = |m: &llm::Message| {
        if let (Some(s), None) = (session.as_mut(), &save_err) {
            save_err = s.append(m).err();
        }
    };
    let ws_exts_owned = collect_workspace_exts(&ctx.root);
    let ws_exts: Vec<&str> = ws_exts_owned.iter().map(String::as_str).collect();
    let tool_names: Vec<&str> = tools_list.iter().map(|t| t.name.as_str()).collect();
    let ponytail_level = if agent::ponytail::is_deactivation_command(&a.prompt) {
        agent::ponytail::PonytailLevel::Off
    } else if let Some(ref raw) = a.ponytail {
        agent::ponytail::PonytailLevel::parse(raw)
            .ok_or_else(|| fail(format!("invalid --ponytail level '{raw}' (use: off, lite, full, ultra)")))?
    } else {
        agent::ponytail::resolve_default_level(&cfg)
    };
    let reuse_map = if matches!(ponytail_level, agent::ponytail::PonytailLevel::Off) {
        String::new()
    } else {
        agent::ponytail::format_reuse_map(&ctx.root, 2000)
    };
    let hw_profile = hardware::load_cached_hardware();
    let hw_env = hw_profile.as_ref().map(hardware::format_prompt_envelope);
    let hw_ctx = hw_profile.as_ref().zip(hw_env.as_deref()).map(|(p, env)| {
        agent::prompts::HardwarePromptCtx {
            tier: p.tier.to_prompt_tier(),
            envelope: env,
        }
    });
    let assembled = agent::prompts::assemble_with_ponytail_and_hw(
        &agent::prompts::PromptContext {
            provider_kind: &spec.kind,
            model: spec.model.as_deref(),
            runtime: if is_local {
                agent::prompts::RuntimeProfile::Local
            } else {
                agent::prompts::RuntimeProfile::Cloud
            },
            user_prompt: &a.prompt,
            workspace_exts: &ws_exts,
            tool_names: &tool_names,
            allow_diffusion: tools::media::diffusion_enabled(&cfg),
        },
        &heart,
        &mind_snap,
        &docs,
        &profile,
        &skills_cat,
        ponytail_level,
        agent::ponytail::PonytailView::Active,
        &reuse_map,
        hw_ctx.as_ref(),
    );
    let prompt = llm::Message::User(format!("{}{}", a.prompt, assembled.guidance));
    save(&prompt);
    let mut messages = history;
    messages.push(prompt);
    let cache = cfg.get("cache.enabled").map(|v| v != "false").unwrap_or(true);
    let req = llm::ChatRequest {
        system: assembled.full_text,
        messages,
        tools: tools_list,
        max_tokens: a.max_tokens,
        effort: Some(req_effort),
        thinking: req_thinking,
        cache,
    };
    let mut on_event = |e: &agent::Event| {
        if json {
            println!("{}", pjson::dumps(&event_json(e)));
        } else {
            match e {
                agent::Event::ToolCall { name, args } => {
                    eprintln!("[{}] {}", term_safe(name), args.chars().take(200).collect::<String>());
                }
                agent::Event::Fallback { from, to, reason } => {
                    eprintln!("[fallback] {} -> {} ({})", term_safe(from), term_safe(to), term_safe(reason));
                }
                agent::Event::Verify { state, checks } => {
                    eprintln!("[verify] {} ({} checks)", term_safe(state), checks.len());
                }
                _ => {}
            }
        }
    };
    let mut verify_cfg = agent::verify::VerifyConfig::from_config(&cfg);
    if a.verify {
        verify_cfg.enabled = true;
    }
    let run_opts = agent::RunOptions {
        verify: verify_cfg.enabled.then_some(verify_cfg),
        interactive_verify_approve: false,
        trace: trace_rec,
        trace_meta,
        prune_batch: agent::prune_batch(is_local, &spec.kind, spec.model.as_deref().unwrap_or(""), cache),
    };
    let result = agent::run_with_options(provider.as_ref(), &ctx, req, a.max_turns, &run_opts, &mut on_event, &mut save);
    if let Some(e) = &save_err {
        eprintln!("peridot: session not fully saved: {e}");
    }
    if let Some(s) = &session {
        if json {
            println!("{}", pjson::dumps(&obj([("type", "session".into()), ("id", s.id.as_str().into())])));
        } else {
            eprintln!("session {} (resume with --resume {})", s.id, s.id);
        }
    }
    let text = result.map_err(fail)?;
    if !json {
        println!("{}", term_safe(&text));
    }
    Ok(())
}

/// `[defaults] data_dir`, else `<prdt_home>` (`%USERPROFILE%\.prdt`).
pub(crate) fn data_dir(cfg: &BTreeMap<String, String>) -> PathBuf {
    cfg.get("defaults.data_dir")
        .map(PathBuf::from)
        .unwrap_or_else(home::prdt_home)
}

/// Every valid `[providers.*] env_key`: bash must not see those either.
pub(crate) fn custom_env_keys(cfg: &BTreeMap<String, String>) -> Vec<String> {
    cfg.iter()
        .filter(|(k, v)| k.starts_with("providers.") && k.ends_with(".env_key") && llm::valid_env_key(v))
        .map(|(_, v)| v.clone())
        .collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
struct TraceArgs {
    id: String,
    timeline: bool,
    export: Option<String>,
    json: bool,
}

fn parse_trace_args(argv: &[String]) -> Result<TraceArgs, String> {
    let mut a = TraceArgs::default();
    let mut i = 0usize;
    while i < argv.len() {
        match argv[i].as_str() {
            "--timeline" => {
                a.timeline = true;
                i += 1;
            }
            "--json" => {
                a.json = true;
                i += 1;
            }
            "--export" => {
                let next = argv.get(i + 1).map(String::as_str);
                if let Some(target) = next.filter(|s| *s == "-" || !s.starts_with("--")) {
                    if !a.id.is_empty()
                        || target == "-"
                        || argv.get(i + 2).is_some_and(|s| !s.starts_with("--"))
                    {
                        a.export = Some(target.to_string());
                        i += 2;
                        continue;
                    }
                }
                a.export = Some("-".to_string());
                i += 1;
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => {
                if !a.id.is_empty() {
                    return Err(format!("unexpected extra argument '{s}'"));
                }
                a.id = s.to_string();
                i += 1;
            }
        }
    }
    if a.id.is_empty() {
        return Err("usage: peridot trace <id> [--timeline] [--export [file|-]] [--json]".into());
    }
    agent::session::check_id(&a.id)?;
    if a.timeline && a.export.is_some() {
        return Err("--timeline and --export cannot be used together".into());
    }
    Ok(a)
}

fn trace_cmd_with_cfg(
    argv: &[String],
    cfg: &BTreeMap<String, String>,
) -> Result<(String, bool), (bool, String)> {
    let a = parse_trace_args(argv).map_err(|e| (false, e))?;
    let fail = |m: String| (a.json, m);
    let tdir = agent::trace::traces_dir(&data_dir(cfg));
    let entries = agent::trace::read_trace_lines(&tdir, &a.id).map_err(fail)?;
    let mut secret_vars: Vec<String> = tools::SECRET_VARS.iter().map(|s| s.to_string()).collect();
    secret_vars.extend(custom_env_keys(cfg));

    if let Some(dest) = a.export {
        let jsonl = agent::trace::export_trace_jsonl(&entries, &secret_vars);
        if dest == "-" {
            return Ok((jsonl, true));
        }
        tools::write_atomic(Path::new(&dest), jsonl.as_bytes()).map_err(fail)?;
        if a.json {
            let out = pjson::dumps(&obj([
                ("ok", true.into()),
                ("id", a.id.as_str().into()),
                ("path", dest.as_str().into()),
                ("count", Value::Int(entries.len() as i64)),
            ]));
            return Ok((out, true));
        }
        return Ok((format!("exported trace {} to {}", a.id, dest), false));
    }

    if a.json {
        let out = pjson::dumps(&obj([
            ("run_id", a.id.as_str().into()),
            ("count", Value::Int(entries.len() as i64)),
            ("entries", Value::Arr(entries)),
        ]));
        return Ok((out, true));
    }

    Ok((agent::trace::format_timeline(&entries), false))
}

fn trace_cmd(argv: &[String]) -> Result<(String, bool), (bool, String)> {
    let cfg = load_config();
    trace_cmd_with_cfg(argv, &cfg)
}

pub(crate) fn list_sessions_text(cfg: &BTreeMap<String, String>) -> Result<String, String> {
    if cfg.get("sessions.enabled").is_some_and(|v| v == "false") {
        return Err("sessions are off: [sessions] enabled = false".into());
    }
    let all = agent::session::list(&data_dir(cfg).join("sessions"));
    if all.is_empty() {
        return Ok("no sessions".into());
    }
    let lines: Vec<String> = all
        .into_iter()
        .map(|s| format!("{}  {}  {:>4}  {}", s.id, agent::session::utc(s.time), s.entries, s.first_prompt))
        .collect();
    Ok(lines.join("\n"))
}

fn list_sessions() -> Result<(), String> {
    let cfg = load_config();
    println!("{}", list_sessions_text(&cfg)?);
    Ok(())
}

pub(crate) fn load_memory_config(cfg: &BTreeMap<String, String>) -> pmem::MemoryConfig {
    let mut m = pmem::MemoryConfig::default();
    if cfg.get("memory.enabled").is_some_and(|v| v == "false") {
        m.enabled = false;
    }
    if let Some(v) = cfg.get("memory.default_budget").and_then(|s| s.parse().ok()) {
        m.default_budget = v;
    }
    if let Some(v) = cfg.get("memory.small_bypass_tokens").and_then(|s| s.parse().ok()) {
        m.small_bypass_tokens = v;
    }
    m
}

fn parse_memory_args(argv: &[String], cwd: &Path) -> Result<(PathBuf, String, Vec<String>), String> {
    let mut root = cwd.to_path_buf();
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        if argv[i] == "--cd" {
            let v = argv.get(i + 1).ok_or("--cd needs a directory")?;
            root = PathBuf::from(v);
            i += 2;
        } else {
            rest.push(argv[i].clone());
            i += 1;
        }
    }
    let sub = rest.first().map(String::as_str).unwrap_or("recall").to_string();
    let sub_args = if rest.is_empty() { Vec::new() } else { rest[1..].to_vec() };
    Ok((root, sub, sub_args))
}

fn memory_cmd_with_cfg(argv: &[String], cfg: &BTreeMap<String, String>, cwd: &Path) -> Result<String, String> {
    let (root, sub, sub_args_vec) = parse_memory_args(argv, cwd)?;
    if matches!(sub.as_str(), "help" | "--help" | "-h") {
        return Ok(MEMORY_USAGE.to_string());
    }
    let mem_cfg = load_memory_config(cfg);
    if !mem_cfg.enabled {
        return Err("memory is off: [memory] enabled = false".into());
    }
    let data = data_dir(cfg);
    let sub_args = sub_args_vec.as_slice();
    let flag_val = |args: &[String], name: &str| -> Option<String> {
        args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
    };
    let has_flag = |args: &[String], name: &str| args.iter().any(|a| a == name);
    let json = has_flag(sub_args, "--json");
    let budget = flag_val(sub_args, "--budget").and_then(|s| s.parse::<usize>().ok());

    let out = match sub.as_str() {
        "init" => {
            let write_agents = has_flag(sub_args, "--write-agents-md");
            let skill_dir = flag_val(sub_args, "--write-skill").map(PathBuf::from);
            pmem::init(&root, &data, &mem_cfg, write_agents, skill_dir.as_deref())?
        }
        "index" => {
            let dirty = has_flag(sub_args, "--dirty");
            pmem::index(&root, &mem_cfg, dirty, json)?
        }
        "recall" => {
            let path = flag_val(sub_args, "--path");
            let topic = flag_val(sub_args, "--topic");
            let query = flag_val(sub_args, "--query");
            let section = flag_val(sub_args, "--section");
            pmem::recall(&root, &mem_cfg, path.as_deref(), topic.as_deref(), query.as_deref(), section.as_deref(), budget, json)?
        }
        "focus" => {
            let pos = memory_positional_args(sub_args);
            let target = pos.first().copied().ok_or("focus needs <path|symbol>")?;
            pmem::focus(&root, &mem_cfg, target, budget, json)?
        }
        "query" => {
            let q = memory_positional_args(sub_args);
            if q.is_empty() {
                return Err("query needs <text>".into());
            }
            pmem::query(&root, &mem_cfg, &q.join(" "), budget, json)?
        }
        "trace" => {
            let pos = memory_positional_args(sub_args);
            let id = pos.first().copied().ok_or("trace needs <id>")?;
            pmem::trace(&root, id, json)?
        }
        "record" => {
            let kind = flag_val(sub_args, "--kind").unwrap_or_else(|| "decision".into());
            let title = flag_val(sub_args, "--title").ok_or("record needs --title")?;
            let body = flag_val(sub_args, "--body").ok_or("record needs --body")?;
            let rationale = flag_val(sub_args, "--rationale").unwrap_or_default();
            let origin = flag_val(sub_args, "--origin").unwrap_or_else(|| "cli".into());
            let supersedes = flag_val(sub_args, "--supersedes");
            let mut anchors = Vec::new();
            for w in sub_args.windows(2) {
                if w[0] == "--anchor" {
                    anchors.push(pmem::store::Anchor { path: w[1].clone(), symbol: None, sha256: String::new() });
                }
            }
            let fact = pmem::store::Fact {
                id: String::new(),
                kind,
                title,
                body,
                rationale,
                anchors,
                tags: Vec::new(),
                origin,
                status: "active".into(),
                created_at: 0,
                supersedes,
            };
            let saved = pmem::record_fact(&root, fact)?;
            format!("recorded fact {} ({})", saved.id, saved.title)
        }
        "ingest" => {
            let src = sub_args.first().map(String::as_str).unwrap_or("-");
            let text = if src == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
                s
            } else {
                std::fs::read_to_string(src).map_err(|e| format!("{src}: {e}"))?
            };
            let n = pmem::import_facts(&root, &text)?;
            format!("ingested {n} facts")
        }
        "build" => {
            let proj = pmem::root::find_project_root(&root);
            let mem_dir = pmem::root::memory_dir(&proj);
            let sessions_dir = data.join("sessions");
            let idx_out = pmem::index(&proj, &mem_cfg, true, false)?;
            let (mined, _) = pmem::build::mine_sessions(&proj, &mem_dir, &sessions_dir, agent::prompts::strip_guidance)?;
            let agents_changed = pmem::build::upsert_agents_md(&proj)?;
            format!("{idx_out}\nmined_session_entries={mined} | agents_md_updated={agents_changed}")
        }
        "compact" => {
            let dry_run = has_flag(sub_args, "--dry-run");
            pmem::compact(&root, dry_run, json)?
        }
        "live" => {
            let kind = sub_args.first().map(String::as_str).unwrap_or("git-status");
            pmem::live_view(&root, kind)?
        }
        "status" => pmem::status(&root, json)?,
        "verify" => pmem::verify(&root, json)?,
        "export" => {
            let proj = pmem::root::find_project_root(&root);
            let mem_dir = pmem::root::memory_dir(&proj);
            let jsonl = pmem::store::export_facts_jsonl(&mem_dir)?;
            if let Some(dest) = sub_args.first().filter(|s| s.as_str() != "-") {
                pmem::store::write_atomic(std::path::Path::new(dest), jsonl.as_bytes())?;
                format!("exported facts to {dest}")
            } else {
                jsonl
            }
        }
        "import" => {
            let src = sub_args.first().map(String::as_str).ok_or("import needs <file | ->")?;
            let text = if src == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
                s
            } else {
                std::fs::read_to_string(src).map_err(|e| format!("{src}: {e}"))?
            };
            let n = pmem::import_facts(&root, &text)?;
            format!("imported {n} facts")
        }
        other => return Err(format!("unknown memory subcommand '{other}'\n\n{MEMORY_USAGE}")),
    };
    Ok(out)
}

fn memory_cmd(argv: &[String]) -> Result<(), String> {
    let cfg = load_config();
    let cwd = std::env::current_dir().unwrap_or_default();
    let out = memory_cmd_with_cfg(argv, &cfg, &cwd)?;
    if !out.is_empty() {
        println!("{}", term_safe(&out));
    }
    Ok(())
}

fn skills_cmd(argv: &[String], cwd: &Path) -> Result<(), String> {
    let sub = argv.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            let cfg = load_config();
            let found = discover_skills(cwd, &cfg);
            if found.is_empty() {
                println!("no skills found in {} or {}", tools::show(&cwd.join("skills")), tools::show(&home::skills_dir()));
            } else {
                for s in found {
                    println!("{} [{}] — {} ({})", s.name, s.targets, s.description, tools::show(&s.path));
                }
            }
            Ok(())
        }
        "install" => {
            let repo = argv.get(1).ok_or("usage: peridot skills install <owner/repo | https://github.com/...>")?;
            let names = setup::install_skills_from_github(repo, &home::skills_dir())?;
            println!("installed skills into {}: {}", tools::show(&home::skills_dir()), names.join(", "));
            Ok(())
        }
        other => Err(format!("unknown skills subcommand '{other}' (use: list, install <repo>)")),
    }
}

fn workspace_cmd(argv: &[String], cwd: &Path) -> Result<(), String> {
    let mut cfg = load_config();
    let mut dirs = configured_extra_dirs(&cfg);
    let sub = argv.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            println!("primary: {}", tools::show(cwd));
            if dirs.is_empty() {
                println!("extra workspaces: (none; add with `peridot workspace add <dir>`)");
            } else {
                for (i, d) in dirs.iter().enumerate() {
                    println!("  [{}] {}", i + 1, tools::show(d));
                }
            }
            Ok(())
        }
        "add" => {
            let target = argv.get(1).ok_or("usage: peridot workspace add <dir>")?;
            let canon = std::fs::canonicalize(target).map_err(|e| format!("{target}: {e}"))?;
            if !canon.is_dir() {
                return Err(format!("{} is not a directory", tools::show(&canon)));
            }
            if !dirs.iter().any(|d| same_workspace_path(d, &canon)) {
                if dirs.len() + 1 >= tools::MAX_WORKSPACES {
                    return Err(format!("workspace limit reached (max {} folders)", tools::MAX_WORKSPACES));
                }
                dirs.push(canon.clone());
            }
            let joined = dirs.iter().map(|d| tools::show(d)).collect::<Vec<_>>().join(";");
            cfg.insert("workspace.folders".into(), joined);
            home::write_config(&cfg)?;
            println!("added workspace: {} (total extra={})", tools::show(&canon), dirs.len());
            Ok(())
        }
        "remove" => {
            let target = argv.get(1).ok_or("usage: peridot workspace remove <dir>")?;
            let canon = std::fs::canonicalize(target).unwrap_or_else(|_| PathBuf::from(target));
            let before = dirs.len();
            dirs.retain(|d| !same_workspace_path(d, &canon) && !tools::show(d).eq_ignore_ascii_case(target));
            if dirs.len() == before {
                return Err(format!("workspace '{target}' not found"));
            }
            if dirs.is_empty() {
                cfg.remove("workspace.folders");
            } else {
                let joined = dirs.iter().map(|d| tools::show(d)).collect::<Vec<_>>().join(";");
                cfg.insert("workspace.folders".into(), joined);
            }
            home::write_config(&cfg)?;
            println!("removed workspace: {target}");
            Ok(())
        }
        other => Err(format!("unknown workspace subcommand '{other}' (use: list, add <dir>, remove <dir>)")),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct VerifyArgs {
    strict: bool,
    json: bool,
    cd: Option<String>,
}

fn parse_verify_args(argv: &[String]) -> Result<VerifyArgs, String> {
    let mut a = VerifyArgs::default();
    let mut it = argv.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--strict" => a.strict = true,
            "--json" => a.json = true,
            "--cd" => a.cd = Some(it.next().cloned().ok_or("--cd needs a directory")?),
            s => return Err(format!("unknown option {s}")),
        }
    }
    Ok(a)
}

fn format_verify_report_text(rep: &agent::verify::VerifyReport) -> String {
    let mut lines = vec![format!("verify: {} ({} checks)", rep.state.as_str(), rep.checks.len())];
    for c in &rep.checks {
        if c.skipped {
            let reason = c.reason.as_deref().unwrap_or("skipped");
            lines.push(format!("  [skip] {} ({reason})", c.command));
        } else if c.timed_out {
            lines.push(format!("  [fail] {} (timed out, {}ms)", c.command, c.duration_ms));
        } else if c.exit_code == Some(0) {
            lines.push(format!("  [ok]   {} ({}ms)", c.command, c.duration_ms));
        } else {
            let code = c
                .exit_code
                .map(|n| n.to_string())
                .unwrap_or_else(|| c.reason.clone().unwrap_or_else(|| "error".into()));
            lines.push(format!("  [fail] {} (exit={code}, {}ms)", c.command, c.duration_ms));
        }
    }
    lines.join("\n")
}

fn verify_cmd_with_cfg(
    argv: &[String],
    cfg: &BTreeMap<String, String>,
    cwd: &Path,
) -> Result<(i32, String, bool), (bool, String)> {
    let a = parse_verify_args(argv).map_err(|e| (false, e))?;
    let root = a.cd.map(PathBuf::from).unwrap_or_else(|| cwd.to_path_buf());
    let scratch = cfg
        .get("defaults.scratch_dir")
        .map(PathBuf::from)
        .or_else(|| std::env::var("PERIDOT_CLI_SCRATCH").ok().map(PathBuf::from))
        .unwrap_or_else(home::tmp_dir);
    let mut ctx = tools::Ctx::new(&root, tools::Mode::WorkspaceWrite, scratch, Box::new(|_| false))
        .map_err(|e| (a.json, e))?;
    ctx.secret_vars.extend(custom_env_keys(cfg));
    let vcfg = agent::verify::VerifyConfig::from_config(cfg);
    let rep = agent::verify::run_verify(&ctx, &vcfg, false);
    let code = rep.state.exit_code(a.strict);
    let out = if a.json {
        pjson::dumps(&obj([
            ("state", rep.state.as_str().into()),
            ("strict", a.strict.into()),
            ("exit_code", Value::Int(code as i64)),
            ("checks", agent::verify::checks_json(&rep.checks)),
        ]))
    } else {
        format_verify_report_text(&rep)
    };
    Ok((code, out, a.json))
}

fn verify_cmd(argv: &[String], cwd: &Path) -> Result<(i32, String, bool), (bool, String)> {
    let cfg = load_config();
    verify_cmd_with_cfg(argv, &cfg, cwd)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RunArgs {
    graph_src: String,
    cd: Option<String>,
    max_concurrency: Option<usize>,
    json: bool,
}

fn parse_run_args(argv: &[String]) -> Result<RunArgs, String> {
    let mut a = RunArgs::default();
    let mut it = argv.iter();
    while let Some(x) = it.next() {
        let mut val = |name: &str| it.next().cloned().ok_or(format!("{name} needs a value"));
        match x.as_str() {
            "--cd" => a.cd = Some(val(x)?),
            "--max-concurrency" => {
                let n: usize = val(x)?
                    .parse()
                    .map_err(|_| "--max-concurrency needs a positive integer")?;
                if n == 0 {
                    return Err("--max-concurrency must be >= 1".into());
                }
                a.max_concurrency = Some(n);
            }
            "--json" => a.json = true,
            "-" => {
                if !a.graph_src.is_empty() {
                    return Err("unexpected extra argument '-'".into());
                }
                a.graph_src = "-".into();
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => {
                if !a.graph_src.is_empty() {
                    return Err(format!("unexpected extra argument '{s}'"));
                }
                a.graph_src = s.to_string();
            }
        }
    }
    if a.graph_src.is_empty() {
        return Err("missing <graph.json | ->".into());
    }
    Ok(a)
}

fn run_cmd(argv: &[String], cwd: &Path) -> Result<(i32, String, bool), (bool, String)> {
    let a = parse_run_args(argv).map_err(|e| (false, format!("{e}\n\n{USAGE}")))?;
    let json = a.json;
    let fail = |m: String| (json, m);

    if orchestrate::current_subagent_depth() >= 1 {
        return Err(fail("subagent recursion depth exceeded (max depth 1)".into()));
    }

    let raw = if a.graph_src == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| fail(e.to_string()))?;
        s
    } else {
        std::fs::read_to_string(&a.graph_src).map_err(|e| fail(format!("{}: {e}", a.graph_src)))?
    };

    let parsed = pjson::parse(&raw).map_err(|e| fail(format!("invalid task graph JSON: {e}")))?;
    let graph = orchestrate::TaskGraph::from_json(&parsed).map_err(fail)?;
    let cfg = load_config();
    let root = a.cd.map(PathBuf::from).unwrap_or_else(|| cwd.to_path_buf());
    let spec = resolve_provider_spec(&cfg, None, None, None);
    let max_c = orchestrate::resolve_max_concurrency(&cfg, a.max_concurrency, &graph, &spec.kind);
    let res = orchestrate::run_graph(&graph, &root, &cfg, max_c, None).map_err(fail)?;
    let code = if res.has_failures() { 1 } else { 0 };
    let out = if json {
        pjson::dumps(&res.to_json())
    } else {
        orchestrate::format_summary(&res)
    };
    Ok((code, out, json))
}

fn debt_cmd(argv: &[String], cwd: &Path) -> Result<(String, bool), String> {
    let mut target = cwd.to_path_buf();
    let mut json = false;
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--cd" => target = PathBuf::from(it.next().ok_or("--cd needs a path")?),
            "--json" => json = true,
            other => return Err(format!("unknown debt option '{other}' (use: --cd <dir>, --json)")),
        }
    }
    let markers = tools::debt::scan_debt(&target);
    if json {
        let arr: Vec<Value> = markers
            .iter()
            .map(|m| {
                obj([
                    ("file", m.file.as_str().into()),
                    ("line", (m.line as i64).into()),
                    ("summary", m.summary.as_str().into()),
                    ("ceiling", m.ceiling.as_deref().unwrap_or("").into()),
                    ("upgrade", m.upgrade.as_deref().unwrap_or("").into()),
                    ("no_trigger", m.no_trigger.into()),
                ])
            })
            .collect();
        Ok((pjson::dumps(&Value::Arr(arr)), true))
    } else {
        Ok((tools::debt::format_debt_report(&markers), false))
    }
}

pub(crate) fn projects_list_and_prune(projects_txt: &Path, prune: bool) -> Result<(Vec<(String, String)>, usize), String> {
    let Ok(raw) = std::fs::read_to_string(projects_txt) else {
        return Ok((Vec::new(), 0));
    };
    let mut kept = Vec::new();
    let mut kept_lines = Vec::new();
    let mut removed = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, '\t');
        let id = parts.next().unwrap_or("").trim();
        let path_str = parts.next().unwrap_or("").trim();
        if id.is_empty() || path_str.is_empty() {
            continue;
        }
        if prune && !Path::new(path_str).exists() {
            removed += 1;
            continue;
        }
        kept.push((id.to_string(), path_str.to_string()));
        kept_lines.push(format!("{id}\t{path_str}"));
    }
    if prune && removed > 0 {
        let body = if kept_lines.is_empty() { String::new() } else { format!("{}\n", kept_lines.join("\n")) };
        tools::write_atomic(projects_txt, body.as_bytes())?;
    }
    Ok((kept, removed))
}

fn projects_cmd(argv: &[String]) -> Result<String, String> {
    let cfg = load_config();
    let projects_txt = data_dir(&cfg).join("projects.txt");
    let sub = argv.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            let (rows, _) = projects_list_and_prune(&projects_txt, false)?;
            if rows.is_empty() {
                Ok("no registered projects yet (run `peridot memory init` inside a repo)".into())
            } else {
                Ok(rows
                    .iter()
                    .map(|(id, p)| {
                        let exists = if Path::new(p).exists() { "ok" } else { "missing" };
                        format!("{id}\t[{exists}]\t{p}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
        }
        "prune" => {
            let (rows, removed) = projects_list_and_prune(&projects_txt, true)?;
            Ok(format!("pruned {removed} missing project(s); {} remaining", rows.len()))
        }
        other => Err(format!("unknown projects subcommand '{other}' (use: list, prune)")),
    }
}

#[cfg(test)]
mod project_tests {
    use super::*;

    #[test]
    fn projects_list_and_prune_removes_missing_only() {
        let base = tools::test_scratch_dir("projects_prune");
        let _ = std::fs::remove_dir_all(&base);
        let alive = base.join("alive");
        std::fs::create_dir_all(&alive).unwrap();
        let missing = base.join("gone");
        let ptxt = base.join("projects.txt");
        let content = format!(
            "aaaa1111bbbb2222\t{}\ncccc3333dddd4444\t{}\n",
            tools::show(&alive),
            tools::show(&missing)
        );
        std::fs::write(&ptxt, content).unwrap();

        let (before, _) = projects_list_and_prune(&ptxt, false).unwrap();
        assert_eq!(before.len(), 2);

        let (after, removed) = projects_list_and_prune(&ptxt, true).unwrap();
        assert_eq!(removed, 1);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].0, "aaaa1111bbbb2222");

        let _ = std::fs::remove_dir_all(&base);
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    match argv.first().map(String::as_str) {
        Some("--acp") => {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let res = acp::serve_stdio(stdin.lock(), stdout.lock(), |_sid, prompt| {
                Ok(format!("peridot-acp received: {prompt}"))
            });
            match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("peridot acp: {}", term_safe(&e));
                    ExitCode::FAILURE
                }
            }
        }
        Some("setup") => match setup::run_wizard(argv.get(1).map(String::as_str), &cwd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("config") => match setup::run_config() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("doctor") => {
            if argv.iter().any(|a| a == "--hw") {
                let hw = hardware::detect_hardware();
                let saved = hardware::save_hardware_profile(&hw);
                println!("{}", hardware::format_prompt_envelope(&hw));
                if let Ok(p) = saved {
                    println!("saved: {}", tools::show(&p));
                }
            }
            match setup::run_doctor(&cwd) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("peridot: {}", term_safe(&e));
                    ExitCode::FAILURE
                }
            }
        }
        Some("skills") => match skills_cmd(&argv[1..], &cwd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("workspace" | "ws") => match workspace_cmd(&argv[1..], &cwd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("debt") => match debt_cmd(&argv[1..], &cwd) {
            Ok((out, json)) => {
                if json {
                    println!("{out}");
                } else {
                    println!("{}", term_safe(&out));
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("media") => match media::media_cmd(&argv[1..], &cwd) {
            Ok(out) => {
                println!("{}", term_safe(&out));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("models") => match hub::models_cmd(&argv[1..]) {
            Ok(out) => {
                println!("{}", term_safe(&out));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("onboarding") => match setup::run_onboarding(&cwd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("tips") | Some("tip") => {
            let mut cfg = load_config();
            match argv.get(1).map(String::as_str) {
                Some("off") | Some("disable") => {
                    tips::set_tips_enabled(&mut cfg, false);
                    let _ = home::write_config(&cfg);
                    println!("Contextual tips turned OFF (re-enable with `peridot tip on` or `/tip on`).");
                }
                Some("on") | Some("enable") => {
                    tips::set_tips_enabled(&mut cfg, true);
                    let _ = home::write_config(&cfg);
                    println!("Contextual tips turned ON. {}", tips::OPT_OUT_FOOTER);
                }
                Some("list") | Some("all") => println!("{}", tips::TipEngine::format_all()),
                _ => {
                    println!(
                        "tips enabled: {}\n{}",
                        tips::tips_enabled(&cfg),
                        tips::OPT_OUT_FOOTER
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Some("theme") => {
            let sub = argv.get(1).map(String::as_str).unwrap_or("list");
            match sub {
                "list" => {
                    println!("Built-in themes:");
                    for tk in theme::ThemeKind::all() {
                        println!("  {:<14} {}", tk.name(), tk.description());
                    }
                    let custom = theme::list_custom_themes();
                    if !custom.is_empty() {
                        println!("Custom themes ({}):", home::themes_dir().display());
                        for c in custom {
                            println!("  {c}");
                        }
                    }
                    ExitCode::SUCCESS
                }
                "custom" => match theme::prompt_custom_theme() {
                    Ok((ct, _, path)) => {
                        let mut cfg = load_config();
                        cfg.insert("ui.theme".into(), ct.name.clone());
                        let _ = home::write_config(&cfg);
                        println!("Saved custom theme '{}' -> {} (activated)", ct.name, path.display());
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("peridot: {}", term_safe(&e));
                        ExitCode::FAILURE
                    }
                },
                name => {
                    let target = if name == "set" {
                        argv.get(2).map(String::as_str).unwrap_or("")
                    } else {
                        name
                    };
                    if let Some((resolved, _)) = theme::resolve_active_palette(target) {
                        let mut cfg = load_config();
                        cfg.insert("ui.theme".into(), resolved.clone());
                        if let Err(e) = home::write_config(&cfg) {
                            eprintln!("peridot: {e}");
                            return ExitCode::FAILURE;
                        }
                        println!("Theme set to '{resolved}'");
                        ExitCode::SUCCESS
                    } else {
                        eprintln!("peridot: unknown theme '{target}' (try `peridot theme list` or `peridot theme custom`)");
                        ExitCode::FAILURE
                    }
                }
            }
        }
        Some("wire") => match wire::wire_cmd(&argv[1..], &cwd) {
            Ok(out) => {
                println!("{}", term_safe(&out));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("projects") => match projects_cmd(&argv[1..]) {
            Ok(out) => {
                println!("{}", term_safe(&out));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("exec") => match exec(&argv[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err((json, msg)) => {
                if json {
                    println!("{}", pjson::dumps(&obj([("type", "error".into()), ("message", msg.as_str().into())])));
                } else {
                    eprintln!("peridot: {}", term_safe(&msg));
                }
                ExitCode::FAILURE
            }
        },
        Some("run") => match run_cmd(&argv[1..], &cwd) {
            Ok((code, out, json)) => {
                if !out.is_empty() {
                    if json {
                        println!("{out}");
                    } else {
                        println!("{}", term_safe(&out));
                    }
                }
                if code == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(code as u8)
                }
            }
            Err((json, msg)) => {
                if json {
                    println!("{}", pjson::dumps(&obj([("type", "error".into()), ("message", msg.as_str().into())])));
                } else {
                    eprintln!("peridot: {}", term_safe(&msg));
                }
                ExitCode::FAILURE
            }
        },
        Some("arena") => match arena::arena_cmd(&argv[1..], &cwd) {
            Ok((code, out, json)) => {
                if !out.is_empty() {
                    if json {
                        println!("{out}");
                    } else {
                        println!("{}", term_safe(&out));
                    }
                }
                if code == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(code as u8)
                }
            }
            Err((json, msg)) => {
                if json {
                    println!("{}", pjson::dumps(&obj([("type", "error".into()), ("message", msg.as_str().into())])));
                } else {
                    eprintln!("peridot: {}", term_safe(&msg));
                }
                ExitCode::FAILURE
            }
        },
        Some("verify") => match verify_cmd(&argv[1..], &cwd) {
            Ok((code, out, json)) => {
                if !out.is_empty() {
                    if json {
                        println!("{out}");
                    } else {
                        println!("{}", term_safe(&out));
                    }
                }
                if code == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(code as u8)
                }
            }
            Err((json, msg)) => {
                if json {
                    println!("{}", pjson::dumps(&obj([("type", "error".into()), ("message", msg.as_str().into())])));
                } else {
                    eprintln!("peridot: {}", term_safe(&msg));
                }
                ExitCode::FAILURE
            }
        },
        Some("sessions") => match list_sessions() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {e}");
                ExitCode::FAILURE
            }
        },
        Some("trace") => match trace_cmd(&argv[1..]) {
            Ok((out, raw)) => {
                if !out.is_empty() {
                    if raw {
                        print!("{out}");
                        if !out.ends_with('\n') {
                            println!();
                        }
                    } else {
                        println!("{}", term_safe(&out));
                    }
                }
                ExitCode::SUCCESS
            }
            Err((json, msg)) => {
                if json {
                    println!("{}", pjson::dumps(&obj([("type", "error".into()), ("message", msg.as_str().into())])));
                } else {
                    eprintln!("peridot: {}", term_safe(&msg));
                }
                ExitCode::FAILURE
            }
        },
        Some("memory" | "mem") => match memory_cmd(&argv[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some("--version" | "-V") => {
            println!("peridot {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some("tui") => match parse_tui_opts(&argv[1..]).and_then(tui::run) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        None => match tui::run(TuiOpts::default()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        Some(first) if first.starts_with("--") => match parse_tui_opts(&argv).and_then(tui::run) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("peridot: {}", term_safe(&e));
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_sections_and_quotes() {
        let c = parse_config("\u{feff}# c\n[cloud]\nenabled = false\n[defaults]\nprovider = \"anthropic\"  # note\nmodel=claude-opus-5-5\n");
        assert_eq!(c.get("cloud.enabled").map(String::as_str), Some("false"));
        assert_eq!(c.get("defaults.provider").map(String::as_str), Some("anthropic"));
        assert_eq!(c.get("defaults.model").map(String::as_str), Some("claude-opus-5-5"));
    }

    #[test]
    fn config_round_trip_preserves_windows_backslashes_and_hashes() {
        let _guard = home::env_lock();
        let scratch = tools::test_scratch_dir("pcli_cfg_roundtrip");
        let _ = std::fs::remove_dir_all(&scratch);
        let prev_home = std::env::var("PERIDOT_HOME").ok();
        let prev_cfg = std::env::var("PERIDOT_CLI_CONFIG").ok();
        std::env::set_var("PERIDOT_HOME", &scratch);
        std::env::remove_var("PERIDOT_CLI_CONFIG");

        let mut cfg = BTreeMap::new();
        cfg.insert("workspace.folders".into(), r"E:\Peridot-bin;E:\My #1 Dir\proj".into());
        cfg.insert("engine.model".into(), r"E:\Peridot\models\qwen.gguf".into());
        home::write_config(&cfg).unwrap();
        let loaded = load_config();
        assert_eq!(loaded.get("workspace.folders").map(String::as_str), Some(r"E:\Peridot-bin;E:\My #1 Dir\proj"));
        assert_eq!(loaded.get("engine.model").map(String::as_str), Some(r"E:\Peridot\models\qwen.gguf"));

        home::write_config(&loaded).unwrap();
        let loaded2 = load_config();
        assert_eq!(loaded, loaded2);

        if let Some(v) = prev_home { std::env::set_var("PERIDOT_HOME", v); } else { std::env::remove_var("PERIDOT_HOME"); }
        if let Some(v) = prev_cfg { std::env::set_var("PERIDOT_CLI_CONFIG", v); } else { std::env::remove_var("PERIDOT_CLI_CONFIG"); }
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn args() {
        let v: Vec<String> = ["--provider", "gemini", "--json", "fix", "the", "bug"].iter().map(|s| s.to_string()).collect();
        let a = parse_args(&v).unwrap();
        assert_eq!(a.provider.as_deref(), Some("gemini"));
        assert!(a.json);
        assert_eq!(a.prompt, "fix the bug");
        assert!(parse_args(&["--mode".to_string()]).is_err());
        assert!(parse_args(&["--bogus".to_string(), "x".to_string()]).is_err());
    }

    #[test]
    fn plan_flag() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_args(&v(&["--plan", "x"])).unwrap().mode.as_deref(), Some("read-only"));
        assert!(parse_args(&v(&["--plan", "--mode", "yolo", "x"])).is_err());
        assert!(parse_args(&v(&["--mode", "yolo", "--plan", "x"])).is_err());
        assert!(parse_args(&v(&["--mode", "read-only", "--plan", "x"])).is_ok());
        assert_eq!(parse_args(&v(&["--resume", "abc@e3", "x"])).unwrap().resume.as_deref(), Some("abc@e3"));
    }

    #[test]
    fn escape_codes_are_neutralised() {
        assert_eq!(term_safe("ok\x1b[2K\rfake\x07\n\tnext"), "ok?[2K?fake?\n\tnext");
    }

    #[test]
    fn named_providers_and_env_keys() {
        let c = parse_config("[providers.proxy]\nkind = \"openai\"\nenv_key = \"PROXY_KEY\"\n[providers.bad]\nenv_key = \"bad key\"\n");
        assert_eq!(c.get("providers.proxy.kind").map(String::as_str), Some("openai"));
        assert_eq!(custom_env_keys(&c), vec!["PROXY_KEY".to_string()]);
    }

    #[test]
    fn memory_args_help_and_disabled_config() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let cwd = Path::new(r"E:\Peridot CLI");

        let (r, sub, rest) = parse_memory_args(&v(&["--cd", r"E:\Other", "focus", "src/main.rs"]), cwd).unwrap();
        assert_eq!(r, PathBuf::from(r"E:\Other"));
        assert_eq!(sub, "focus");
        assert_eq!(rest, vec!["src/main.rs"]);

        let (r, sub, rest) = parse_memory_args(&v(&["query", "foo", "bar", "--json"]), cwd).unwrap();
        assert_eq!(r, cwd);
        assert_eq!(sub, "query");
        assert_eq!(rest, vec!["foo", "bar", "--json"]);

        let (_, sub, _) = parse_memory_args(&v(&["compact", "--dry-run"]), cwd).unwrap();
        assert_eq!(sub, "compact");

        let help_out = memory_cmd_with_cfg(&v(&["--help"]), &BTreeMap::new(), cwd).unwrap();
        assert!(help_out.contains("peridot memory") && help_out.contains("focus <path|symbol>"));

        let mut off_cfg = BTreeMap::new();
        off_cfg.insert("memory.enabled".to_string(), "false".to_string());
        let err = memory_cmd_with_cfg(&v(&["status"]), &off_cfg, cwd).unwrap_err();
        assert!(err.contains("memory is off"));
    }

    #[test]
    fn tui_opts_parsing() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let opts = parse_tui_opts(&v(&["--provider", "nim", "--plan", "--cd", r"E:\Peridot CLI"])).unwrap();
        assert_eq!(opts.provider.as_deref(), Some("nim"));
        assert_eq!(opts.mode.as_deref(), Some("read-only"));
        assert_eq!(opts.cd.as_deref(), Some(r"E:\Peridot CLI"));
        assert!(!opts.verify);
        assert!(parse_tui_opts(&v(&["--verify"])).unwrap().verify);
        assert!(parse_tui_opts(&v(&["--unknown"])).is_err());
    }

    #[test]
    fn verify_args_and_strict_exit_codes() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let va = parse_verify_args(&v(&["--strict", "--json", "--cd", r"E:\Repo"])).unwrap();
        assert!(va.strict && va.json);
        assert_eq!(va.cd.as_deref(), Some(r"E:\Repo"));
        assert!(parse_verify_args(&v(&["--cd"])).is_err());
        assert!(parse_verify_args(&v(&["--bogus"])).is_err());

        // exec --verify flag
        assert!(parse_args(&v(&["--verify", "fix", "bug"])).unwrap().verify);

        // verify_cmd_with_cfg: empty dir -> UNVERIFIED (exit 0 normally, 1 with --strict)
        let d = tools::test_scratch_dir("pcli_verify_cmd");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let empty_cfg = BTreeMap::new();
        let (code_norm, out_norm, _) = verify_cmd_with_cfg(&v(&[]), &empty_cfg, &d).unwrap();
        assert_eq!(code_norm, 0);
        assert!(out_norm.contains("UNVERIFIED"), "{out_norm}");
        let (code_strict, out_json, is_json) = verify_cmd_with_cfg(&v(&["--strict", "--json"]), &empty_cfg, &d).unwrap();
        assert_eq!(code_strict, 1);
        assert!(is_json);
        let parsed = pjson::parse(&out_json).unwrap();
        assert_eq!(parsed.get("state").and_then(|x| x.as_str()), Some("UNVERIFIED"));
        assert_eq!(parsed.get("exit_code").and_then(|x| x.as_int()), Some(1));

        // Passing configured command -> VERIFIED -> exit 0 even with --strict
        let mut ok_cfg = BTreeMap::new();
        ok_cfg.insert("verify.commands".into(), "echo verify-ok".into());
        let (code_ok, _, _) = verify_cmd_with_cfg(&v(&["--strict"]), &ok_cfg, &d).unwrap();
        assert_eq!(code_ok, 0);

        // Failing configured command -> FAILED -> exit 1 even without --strict
        let mut fail_cfg = BTreeMap::new();
        #[cfg(windows)]
        fail_cfg.insert("verify.commands".into(), "exit /b 3".into());
        #[cfg(not(windows))]
        fail_cfg.insert("verify.commands".into(), "exit 3".into());
        let (code_fail, out_fail, _) = verify_cmd_with_cfg(&v(&[]), &fail_cfg, &d).unwrap();
        assert_eq!(code_fail, 1);
        assert!(out_fail.contains("FAILED"), "{out_fail}");

        // Partially verified via pyproject.toml (without pytest) + --strict -> exit 1
        std::fs::write(d.join("pyproject.toml"), "[project]\nname=\"demo\"\n").unwrap();
        let (code_py_strict, _, _) = verify_cmd_with_cfg(&v(&["--strict"]), &empty_cfg, &d).unwrap();
        assert_eq!(code_py_strict, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn memory_positional_and_workspace_dedup() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            memory_positional_args(&v(&["--budget", "1200", "src/main.rs", "--json"])),
            vec!["src/main.rs"]
        );
        assert_eq!(
            memory_positional_args(&v(&["auth", "--budget", "900", "tokens"])),
            vec!["auth", "tokens"]
        );
        assert!(same_workspace_path(Path::new(r"\\?\E:\Peridot CLI"), Path::new(r"E:\Peridot CLI")));
    }

    #[test]
    fn fallback_event_json_and_delegate_tool_offering() {
        let ev = agent::Event::Fallback {
            from: "anthropic:claude-opus-5-5".into(),
            to: "openai:gpt-6.2-astra".into(),
            reason: "HTTP 500".into(),
        };
        let j = event_json(&ev);
        assert_eq!(j.get("type").and_then(|v| v.as_str()), Some("fallback"));
        assert_eq!(j.get("from").and_then(|v| v.as_str()), Some("anthropic:claude-opus-5-5"));
        assert_eq!(j.get("to").and_then(|v| v.as_str()), Some("openai:gpt-6.2-astra"));
        assert_eq!(j.get("reason").and_then(|v| v.as_str()), Some("HTTP 500"));

        let mut cfg = BTreeMap::new();
        // Cloud disabled -> offline local omits local_model and delegate
        let mut offline_cfg = BTreeMap::new();
        offline_cfg.insert("cloud.enabled".into(), "false".into());
        let local_offline = build_tool_specs(&offline_cfg, "llama-server", "llama-server", None);
        assert!(!local_offline.iter().any(|t| t.name == "local_model"));
        assert!(!local_offline.iter().any(|t| t.name == "delegate"));

        // Cloud enabled (bidirectional) -> local orchestrator may call delegate/subagent to reach cloud
        let local_bidir = build_tool_specs(&cfg, "llama-server", "llama-server", None);
        assert!(!local_bidir.iter().any(|t| t.name == "local_model"));
        assert!(local_bidir.iter().any(|t| t.name == "delegate"));
        assert!(local_bidir.iter().any(|t| t.name == "subagent"));

        let cloud_plain = build_tool_specs(&cfg, "anthropic", "anthropic", None);
        assert!(cloud_plain.iter().any(|t| t.name == "local_model"));
        assert!(!cloud_plain.iter().any(|t| t.name == "delegate"));

        // Distinct role configured -> delegate offered even when active is local
        cfg.insert("models.roles.planner".into(), "anthropic:claude-opus-5-5".into());
        let local_with_role = build_tool_specs(&cfg, "llama-server", "llama-server", None);
        assert!(!local_with_role.iter().any(|t| t.name == "local_model"));
        assert!(local_with_role.iter().any(|t| t.name == "delegate"));

        // no_delegate strips both local_model and delegate
        let exec_no_del = build_exec_tool_specs(&cfg, "anthropic", "anthropic", None, true);
        assert!(!exec_no_del.iter().any(|t| t.name == "local_model"));
        assert!(!exec_no_del.iter().any(|t| t.name == "delegate"));
    }

    #[test]
    fn no_delegate_and_run_args_parsing() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let a = parse_args(&v(&["--no-delegate", "--mode", "read-only", "-"])).unwrap();
        assert!(a.no_delegate);
        assert_eq!(a.mode.as_deref(), Some("read-only"));
        assert_eq!(a.prompt, "-");

        let r = parse_run_args(&v(&["--cd", r"E:\Repo", "--max-concurrency", "3", "--json", "graph.json"])).unwrap();
        assert_eq!(r.graph_src, "graph.json");
        assert_eq!(r.cd.as_deref(), Some(r"E:\Repo"));
        assert_eq!(r.max_concurrency, Some(3));
        assert!(r.json);

        let r_stdin = parse_run_args(&v(&["-", "--json"])).unwrap();
        assert_eq!(r_stdin.graph_src, "-");
        assert!(r_stdin.json);

        assert!(parse_run_args(&v(&["--json"])).is_err());
        assert!(parse_run_args(&v(&["--max-concurrency", "0", "-"])).is_err());
    }

    #[test]
    fn trace_args_timeline_json_and_redacted_export() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();

        let p1 = parse_trace_args(&v(&["cafe-0001", "--timeline"])).unwrap();
        assert_eq!(p1.id, "cafe-0001");
        assert!(p1.timeline);
        assert!(p1.export.is_none());

        let p2 = parse_trace_args(&v(&["cafe-0001", "--export"])).unwrap();
        assert_eq!(p2.export.as_deref(), Some("-"));

        let p3 = parse_trace_args(&v(&["cafe-0001", "--export", "out.jsonl", "--json"])).unwrap();
        assert_eq!(p3.export.as_deref(), Some("out.jsonl"));
        assert!(p3.json);

        let p4 = parse_trace_args(&v(&["--export", "out.jsonl", "cafe-0001"])).unwrap();
        assert_eq!(p4.id, "cafe-0001");
        assert_eq!(p4.export.as_deref(), Some("out.jsonl"));

        assert!(parse_trace_args(&v(&["../bad"])).is_err());
        assert!(parse_trace_args(&v(&["cafe-0001", "--timeline", "--export", "-"])).is_err());
        assert!(parse_trace_args(&v(&[])).is_err());

        let d = tools::test_scratch_dir("pcli_trace_cmd");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut cfg = BTreeMap::new();
        cfg.insert("defaults.data_dir".into(), tools::show(&d));

        let tdir = agent::trace::traces_dir(&d);
        let meta = agent::trace::TraceMeta {
            provider: "openai".into(),
            model: "gpt-6.2-astra".into(),
            effort: Some("medium".into()),
            parent_run_id: None,
        };
        let rec = agent::trace::TraceRecorder::new(&tdir, "cafe-0099", meta.clone(), false, vec![]).unwrap();
        rec.record_turn_start(Some(&meta), 1, "abcd1234");
        rec.record_tool_call(
            Some(&meta),
            1,
            "bash",
            "allow",
            5,
            Some(0),
            Some("secret=sk-ant-1234567890abcdef"),
            None,
        );
        rec.record_turn_end(Some(&meta), 1, 9, Some("completed"));

        let (tl_out, tl_raw) = trace_cmd_with_cfg(&v(&["cafe-0099", "--timeline"]), &cfg).unwrap();
        assert!(!tl_raw);
        assert!(tl_out.contains("trace cafe-0099 (3 events)") && tl_out.contains("bash decision=allow exit=0"), "{tl_out}");

        let (json_out, json_raw) = trace_cmd_with_cfg(&v(&["cafe-0099", "--json"]), &cfg).unwrap();
        assert!(json_raw);
        let parsed = pjson::parse(&json_out).unwrap();
        assert_eq!(parsed.get("run_id").and_then(|x| x.as_str()), Some("cafe-0099"));
        assert_eq!(parsed.get("count").and_then(|x| x.as_int()), Some(3));

        let (stdout_export, exp_raw) = trace_cmd_with_cfg(&v(&["cafe-0099", "--export", "-"]), &cfg).unwrap();
        assert!(exp_raw);
        assert!(!stdout_export.contains("sk-ant-1234567890abcdef"), "{stdout_export}");
        assert!(stdout_export.contains("secret=***"), "{stdout_export}");

        let export_file = d.join("exported.trace.jsonl");
        let export_file_str = tools::show(&export_file);
        let (file_msg, file_raw) = trace_cmd_with_cfg(&v(&["cafe-0099", "--export", &export_file_str]), &cfg).unwrap();
        assert!(!file_raw);
        assert!(file_msg.contains("exported trace cafe-0099"), "{file_msg}");
        let written = std::fs::read_to_string(&export_file).unwrap();
        assert!(!written.contains("sk-ant-1234567890abcdef"), "{written}");
        assert!(written.contains("secret=***"), "{written}");

        let _ = std::fs::remove_dir_all(&d);
    }
}

fn memory_positional_args(args: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--budget" {
            i += 2;
            continue;
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        out.push(a);
        i += 1;
    }
    out
}

fn same_workspace_path(a: &Path, b: &Path) -> bool {
    let sa = tools::show(a);
    let sb = tools::show(b);
    if cfg!(windows) {
        sa.eq_ignore_ascii_case(&sb)
    } else {
        sa == sb
    }
}
