// Engineered by uncoalesced
//! Real integration test for `tools::mcp::McpManager` against the `pmem-mcp` binary.

use pjson::{obj, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

fn find_pmem_mcp_bin() -> PathBuf {
    let exe_name = if cfg!(windows) {
        "pmem-mcp.exe"
    } else {
        "pmem-mcp"
    };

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

    if let Ok(cur) = std::env::current_exe() {
        if let Some(grandparent) = cur.parent().and_then(|p| p.parent()) {
            let candidate = grandparent.join(exe_name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let debug_fallback = workspace_root.join("target").join("debug").join(exe_name);
    assert!(
        debug_fallback.is_file(),
        "pmem-mcp binary not found at {}",
        debug_fallback.display()
    );
    debug_fallback
}

#[test]
fn real_pmem_mcp_lists_seven_tools_and_executes_status_after_approval() {
    let pid = std::process::id();
    let repo = tools::test_scratch_dir(&format!("pcli_mcp_pmem_integration_{pid}"));
    let _ = fs::remove_dir_all(&repo);
    fs::create_dir_all(&repo).unwrap();

    let mem_cfg = pmem::MemoryConfig::default();
    pmem::init(&repo, &repo.join(".peridot").join("data"), &mem_cfg, false, None).unwrap();

    let pmem_bin = find_pmem_mcp_bin();
    let mut cfg_map = BTreeMap::new();
    cfg_map.insert("mcp.pmem.command".into(), tools::show(&pmem_bin));
    cfg_map.insert("mcp.pmem.args".into(), format!("--cd;{}", tools::show(&repo)));
    let configs = tools::mcp::configs_from_map(&cfg_map).unwrap();

    let secret_vars: Vec<String> = tools::SECRET_VARS.iter().map(|s| s.to_string()).collect();
    let mgr = Rc::new(tools::mcp::McpManager::from_configs(configs, &repo, &secret_vars).unwrap());

    let discovered: BTreeSet<String> = mgr
        .tools()
        .into_iter()
        .map(|t| t.exposed_name.clone())
        .collect();
    let expected: BTreeSet<String> = [
        "mcp__pmem__peridot_memory_recall",
        "mcp__pmem__peridot_memory_focus",
        "mcp__pmem__peridot_memory_query",
        "mcp__pmem__peridot_memory_trace",
        "mcp__pmem__peridot_memory_write",
        "mcp__pmem__peridot_memory_status",
        "mcp__pmem__peridot_memory_compact",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    assert_eq!(discovered, expected);

    let mut ctx = tools::Ctx::new(
        &repo,
        tools::Mode::Yolo,
        repo.join(".scratch"),
        Box::new(|_| false),
    )
    .unwrap();
    ctx.mcp_policies = mgr.policies();
    let mgr_call = Rc::clone(&mgr);
    ctx.mcp_handler = Some(Box::new(move |name, args| mgr_call.call_tool(name, args)));

    // Strict default-Ask: even under Mode::Yolo (Auto + Full), MCP tool call is denied without approval.
    let denied = tools::run(
        &ctx,
        "mcp__pmem__peridot_memory_status",
        &obj([("json", Value::Bool(true))]),
    )
    .unwrap_err();
    assert!(denied.starts_with("denied"), "{denied}");

    // Approve and execute status.
    ctx.approve = Box::new(|what| what.contains("mcp__pmem__peridot_memory_status"));
    let out = tools::run(
        &ctx,
        "mcp__pmem__peridot_memory_status",
        &obj([("json", Value::Bool(true))]),
    )
    .unwrap();
    let parsed = pjson::parse(&out).expect("status JSON output");
    assert!(parsed.get("modules").and_then(Value::as_arr).is_some(), "{out}");
    assert_eq!(parsed.get("stale_modules").and_then(Value::as_int), Some(0));
    assert_eq!(parsed.get("stale_facts").and_then(Value::as_int), Some(0));

    drop(ctx);
    drop(mgr);
    let _ = fs::remove_dir_all(&repo);
}
