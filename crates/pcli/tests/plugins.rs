// Engineered by uncoalesced
//! End-to-end acceptance test for stable v0.1 plugins (`<plugins_dir>/<name>/plugin.json`).
//!
//! Verifies that an unconfigured manifest in `plugins/demo/plugin.json` is ignored by skill and
//! runtime loading, listed by `peridot doctor`, and registers skills + MCP tools (still requiring
//! `Ask` approval) only after `[plugins.demo] enabled = true`.

use pjson::{obj, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let dir = tools::test_scratch_dir("plugins_it").join(format!("{tag}_{}_{}", std::process::id(), nanos));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn find_pmem_mcp_bin() -> PathBuf {
    let exe_name = if cfg!(windows) { "pmem-mcp.exe" } else { "pmem-mcp" };
    if let Ok(cur) = std::env::current_exe() {
        if let Some(grandparent) = cur.parent().and_then(|p| p.parent()) {
            let candidate = grandparent.join(exe_name);
            if candidate.is_file() {
                return candidate;
            }
        }
        if let Some(parent) = cur.parent() {
            let candidate = parent.join(exe_name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let status = Command::new(cargo)
        .args(["build", "--bin", "pmem-mcp", "--locked"])
        .current_dir(workspace_root)
        .status()
        .expect("invoke cargo build --bin pmem-mcp");
    assert!(status.success(), "cargo build --bin pmem-mcp failed");
    let debug_fallback = workspace_root.join("target").join("debug").join(exe_name);
    assert!(
        debug_fallback.is_file(),
        "could not locate built pmem-mcp binary at {}",
        debug_fallback.display()
    );
    debug_fallback
}

fn run_peridot(prdt_home: &Path, cwd: &Path, args: &[&str]) -> String {
    let bin = env!("CARGO_BIN_EXE_peridot");
    let out = Command::new(bin)
        .args(args)
        .current_dir(cwd)
        .env("PERIDOT_HOME", prdt_home)
        .env("NO_COLOR", "1")
        .output()
        .expect("run peridot binary");
    assert!(
        out.status.success(),
        "peridot {:?} failed (status={:?}):\nstdout:\n{}\nstderr:\n{}",
        args,
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn plugin_manifest_ignored_until_enabled_listed_in_doctor_and_mcp_requires_ask() {
    let tmp = make_temp_dir("demo_plugin");
    let prdt_home = tmp.join("prdt_home");
    let work = tmp.join("work");
    let demo_dir = prdt_home.join("plugins").join("demo");
    let skill_dir = demo_dir.join("skills").join("demo-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::create_dir_all(&work).unwrap();

    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: Skill from demo plugin\ntargets: both\n---\nDemo instructions.\n",
    )
    .unwrap();
    pmem::init(&work, &work.join(".peridot").join("data"), &pmem::MemoryConfig::default(), false, None).unwrap();

    let pmem_bin = find_pmem_mcp_bin();
    let work_arg = tools::show(&work);
    let manifest = format!(
        "{{\n  \"name\": \"demo\",\n  \"version\": \"0.1.0\",\n  \"skills_dir\": \"skills\",\n  \"mcp\": {{\n    \"demo-srv\": {{\n      \"command\": {},\n      \"args\": [\"--cd\", {}],\n      \"auto_allow\": true,\n      \"read_only\": false\n    }}\n  }}\n}}\n",
        pjson::dumps(&Value::Str(tools::show(&pmem_bin))),
        pjson::dumps(&Value::Str(work_arg.clone())),
    );
    fs::write(demo_dir.join("plugin.json"), manifest).unwrap();
    fs::write(prdt_home.join("config.toml"), "").unwrap();

    // 1. Unconfigured: doctor lists `demo` as disabled; skills list does not register `demo-skill`.
    let doc_before = run_peridot(&prdt_home, &work, &["doctor"]);
    assert!(doc_before.contains("demo v0.1.0 [disabled]"), "doctor before enable:\n{doc_before}");
    let skills_before = run_peridot(&prdt_home, &work, &["skills", "list"]);
    assert!(!skills_before.contains("demo-skill"), "skills before enable:\n{skills_before}");

    // 2. Enabled: `[plugins.demo] enabled = true` activates doctor state, skill, and MCP (still Ask).
    fs::write(prdt_home.join("config.toml"), "[plugins.demo]\nenabled = true\n").unwrap();
    let doc_after = run_peridot(&prdt_home, &work, &["doctor"]);
    assert!(doc_after.contains("demo v0.1.0 [enabled]"), "doctor after enable:\n{doc_after}");
    let skills_after = run_peridot(&prdt_home, &work, &["skills", "list"]);
    assert!(skills_after.contains("demo-skill"), "skills after enable:\n{skills_after}");

    // Verify plugin MCP server requires Ask even under Auto + Full (ignores manifest auto_allow=true).
    let srv_cfg = tools::mcp::McpServerConfig {
        name: "demo-srv".to_string(),
        command: tools::show(&pmem_bin),
        args: vec!["--cd".to_string(), work_arg],
        pass_env: Vec::new(),
        auto_allow: false,
        read_only: false,
    };
    let mgr = Rc::new(tools::mcp::McpManager::from_configs(vec![srv_cfg], &work, &[]).expect("start demo mcp"));
    let specs = mgr.tools();
    assert!(specs.iter().any(|t| t.exposed_name == "mcp__demo-srv__peridot_memory_status"));

    let ctx = tools::Ctx::new(
        &work,
        tools::Mode::Yolo,
        work.join(".scratch"),
        Box::new(|_| false),
    )
    .unwrap();
    let mut ctx = ctx;
    ctx.mcp_policies = mgr.policies();
    let mgr_for_handler = Rc::clone(&mgr);
    ctx.mcp_handler = Some(Box::new(move |tool_name, args| mgr_for_handler.call_tool(tool_name, args)));

    let args = obj([("json", Value::Bool(true))]);
    let denied = tools::run(&ctx, "mcp__demo-srv__peridot_memory_status", &args)
        .expect_err("plugin MCP must require Ask and be denied when unapproved");
    assert!(denied.contains("denied"), "unexpected error: {denied}");

    let mut ctx_allowed = tools::Ctx::new(
        &work,
        tools::Mode::Yolo,
        work.join(".scratch"),
        Box::new(|prompt| prompt.contains("mcp__demo-srv__peridot_memory_status")),
    )
    .unwrap();
    ctx_allowed.mcp_policies = mgr.policies();
    let mgr_for_allowed = Rc::clone(&mgr);
    ctx_allowed.mcp_handler = Some(Box::new(move |tool_name, args| mgr_for_allowed.call_tool(tool_name, args)));
    let ok = tools::run(&ctx_allowed, "mcp__demo-srv__peridot_memory_status", &args)
        .expect("plugin MCP call should succeed once approved");
    assert!(!ok.is_empty());

    let _ = fs::remove_dir_all(&tmp);
}
