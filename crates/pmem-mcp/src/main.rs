// Engineered by uncoalesced

use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

pub fn handle_rpc(
    req: &pjson::Value,
    root: &Path,
    sessions_dir: Option<&Path>,
    cfg: &pmem::MemoryConfig,
) -> Option<pjson::Value> {
    let obj = match req {
        pjson::Value::Obj(m) => m,
        _ => return None,
    };

    let id_val = obj.get("id");
    let method_val = obj.get("method")?;
    let method = match method_val {
        pjson::Value::Str(s) => s.as_str(),
        _ => return None,
    };

    if method == "notifications/initialized" || id_val.is_none() || matches!(id_val, Some(pjson::Value::Null)) {
        return None;
    }

    let rpc_id = id_val.cloned().unwrap_or(pjson::Value::Null);

    let mk_response = |result: pjson::Value| -> pjson::Value {
        pjson::obj([
            ("jsonrpc", "2.0".into()),
            ("id", rpc_id.clone()),
            ("result", result),
        ])
    };

    let mk_error = |code: i64, message: &str| -> pjson::Value {
        pjson::obj([
            ("jsonrpc", "2.0".into()),
            ("id", rpc_id.clone()),
            ("error", pjson::obj([
                ("code", code.into()),
                ("message", message.into()),
            ])),
        ])
    };

    match method {
        "initialize" => {
            let res = pjson::obj([
                ("protocolVersion", "2024-11-05".into()),
                ("capabilities", pjson::obj([
                    ("tools", pjson::obj([])),
                ])),
                ("serverInfo", pjson::obj([
                    ("name", "peridot-pmem-mcp".into()),
                    ("version", "0.1.0".into()),
                ])),
            ]);
            Some(mk_response(res))
        }
        "tools/list" => {
            let tools = vec![
                pjson::obj([
                    ("name", "peridot_memory_recall".into()),
                    ("description", "Recall memory state, modules, and facts".into()),
                    ("inputSchema", pjson::obj([
                        ("type", "object".into()),
                        ("properties", pjson::obj([
                            ("path", pjson::obj([("type", "string".into())])),
                            ("topic", pjson::obj([("type", "string".into())])),
                            ("query", pjson::obj([("type", "string".into())])),
                            ("section", pjson::obj([("type", "string".into())])),
                            ("budget", pjson::obj([("type", "integer".into())])),
                            ("json", pjson::obj([("type", "boolean".into())])),
                        ])),
                    ])),
                ]),
                pjson::obj([
                    ("name", "peridot_memory_focus".into()),
                    ("description", "Focus memory on a target file or symbol".into()),
                    ("inputSchema", pjson::obj([
                        ("type", "object".into()),
                        ("properties", pjson::obj([
                            ("target", pjson::obj([("type", "string".into())])),
                            ("budget", pjson::obj([("type", "integer".into())])),
                            ("json", pjson::obj([("type", "boolean".into())])),
                        ])),
                        ("required", pjson::Value::Arr(vec!["target".into()])),
                    ])),
                ]),
                pjson::obj([
                    ("name", "peridot_memory_query".into()),
                    ("description", "Query memory with text search".into()),
                    ("inputSchema", pjson::obj([
                        ("type", "object".into()),
                        ("properties", pjson::obj([
                            ("q", pjson::obj([("type", "string".into())])),
                            ("budget", pjson::obj([("type", "integer".into())])),
                            ("json", pjson::obj([("type", "boolean".into())])),
                        ])),
                        ("required", pjson::Value::Arr(vec!["q".into()])),
                    ])),
                ]),
                pjson::obj([
                    ("name", "peridot_memory_trace".into()),
                    ("description", "Trace a specific memory item or fact".into()),
                    ("inputSchema", pjson::obj([
                        ("type", "object".into()),
                        ("properties", pjson::obj([
                            ("id", pjson::obj([("type", "string".into())])),
                            ("json", pjson::obj([("type", "boolean".into())])),
                        ])),
                        ("required", pjson::Value::Arr(vec!["id".into()])),
                    ])),
                ]),
                pjson::obj([
                    ("name", "peridot_memory_write".into()),
                    ("description", "Write a PMD memory module".into()),
                    ("inputSchema", pjson::obj([
                        ("type", "object".into()),
                        ("properties", pjson::obj([
                            ("id", pjson::obj([("type", "string".into())])),
                            ("topic", pjson::obj([("type", "string".into())])),
                            ("covers", pjson::obj([
                                ("type", "array".into()),
                                ("items", pjson::obj([("type", "string".into())])),
                            ])),
                            ("client", pjson::obj([("type", "string".into())])),
                            ("raw_pmd", pjson::obj([("type", "string".into())])),
                            ("budget_cap", pjson::obj([("type", "integer".into())])),
                        ])),
                        ("required", pjson::Value::Arr(vec!["id".into(), "topic".into(), "raw_pmd".into()])),
                    ])),
                ]),
                pjson::obj([
                    ("name", "peridot_memory_status".into()),
                    ("description", "Check memory status and freshness".into()),
                    ("inputSchema", pjson::obj([
                        ("type", "object".into()),
                        ("properties", pjson::obj([
                            ("json", pjson::obj([("type", "boolean".into())])),
                        ])),
                    ])),
                ]),
                pjson::obj([
                    ("name", "peridot_memory_compact".into()),
                    ("description", "Deduplicate facts, archive missing-anchor facts, and prune weak co-change edges".into()),
                    ("inputSchema", pjson::obj([
                        ("type", "object".into()),
                        ("properties", pjson::obj([
                            ("dry_run", pjson::obj([("type", "boolean".into())])),
                            ("json", pjson::obj([("type", "boolean".into())])),
                        ])),
                    ])),
                ]),
            ];
            Some(mk_response(pjson::obj([("tools", pjson::Value::Arr(tools))])))
        }
        "tools/call" => {
            let params = match obj.get("params") {
                Some(pjson::Value::Obj(m)) => m,
                _ => return Some(mk_error(-32602, "Missing params")),
            };
            let name = match params.get("name") {
                Some(pjson::Value::Str(s)) => s.as_str(),
                _ => return Some(mk_error(-32602, "Missing tool name")),
            };
            let args = match params.get("arguments") {
                Some(pjson::Value::Obj(m)) => m,
                _ => &BTreeMap::new(),
            };

            let get_str = |key: &str| -> Option<String> {
                match args.get(key) {
                    Some(pjson::Value::Str(s)) => Some(s.clone()),
                    _ => None,
                }
            };
            let get_bool = |key: &str| -> Option<bool> {
                match args.get(key) {
                    Some(pjson::Value::Bool(b)) => Some(*b),
                    _ => None,
                }
            };
            let get_usize = |key: &str| -> Option<usize> {
                match args.get(key) {
                    Some(pjson::Value::Int(n)) => usize::try_from(*n).ok(),
                    Some(pjson::Value::Float(n)) if n.is_finite() && *n >= 0.0 => Some(*n as usize),
                    _ => None,
                }
            };
            let get_vec_str = |key: &str| -> Vec<String> {
                match args.get(key) {
                    Some(pjson::Value::Arr(arr)) => {
                        arr.iter().filter_map(|v| match v {
                            pjson::Value::Str(s) => Some(s.clone()),
                            _ => None,
                        }).collect()
                    }
                    _ => Vec::new(),
                }
            };

            let res_result: Result<String, String> = match name {
                "peridot_memory_recall" => {
                    let path = get_str("path");
                    let topic = get_str("topic");
                    let query = get_str("query");
                    let section = get_str("section");
                    let budget = get_usize("budget");
                    let json = get_bool("json").unwrap_or(false);
                    pmem::recall(
                        root,
                        cfg,
                        path.as_deref(),
                        topic.as_deref(),
                        query.as_deref(),
                        section.as_deref(),
                        budget,
                        json,
                    )
                }
                "peridot_memory_focus" => {
                    let target = match get_str("target") {
                        Some(t) => t,
                        None => return Some(mk_error(-32602, "Missing required argument 'target'")),
                    };
                    let budget = get_usize("budget");
                    let json = get_bool("json").unwrap_or(false);
                    pmem::focus(root, cfg, &target, budget, json)
                }
                "peridot_memory_query" => {
                    let q = match get_str("q") {
                        Some(query) => query,
                        None => return Some(mk_error(-32602, "Missing required argument 'q'")),
                    };
                    let budget = get_usize("budget");
                    let json = get_bool("json").unwrap_or(false);
                    pmem::query(root, cfg, &q, budget, json)
                }
                "peridot_memory_trace" => {
                    let id = match get_str("id") {
                        Some(i) => i,
                        None => return Some(mk_error(-32602, "Missing required argument 'id'")),
                    };
                    let json = get_bool("json").unwrap_or(false);
                    pmem::trace(root, &id, json)
                }
                "peridot_memory_write" => {
                    let id = match get_str("id") {
                        Some(i) => i,
                        None => return Some(mk_error(-32602, "Missing required argument 'id'")),
                    };
                    let topic = get_str("topic").unwrap_or_default();
                    let covers = get_vec_str("covers");
                    let client = get_str("client").unwrap_or_else(|| "mcp".to_string());
                    let origin = format!("parent:{}", client);
                    let raw_pmd = match get_str("raw_pmd") {
                        Some(r) => r,
                        None => return Some(mk_error(-32602, "Missing required argument 'raw_pmd'")),
                    };
                    let budget_cap = get_usize("budget_cap").unwrap_or(0);
                    pmem::write_pmd_module(
                        root,
                        sessions_dir,
                        &id,
                        &topic,
                        covers,
                        &origin,
                        &raw_pmd,
                        budget_cap,
                    )
                }
                "peridot_memory_status" => {
                    let json = get_bool("json").unwrap_or(false);
                    pmem::status(root, json)
                }
                "peridot_memory_compact" => {
                    let dry_run = get_bool("dry_run").unwrap_or(false);
                    let json = get_bool("json").unwrap_or(false);
                    pmem::compact(root, dry_run, json)
                }
                _ => Err(format!("Unknown tool: {}", name)),
            };

            match res_result {
                Ok(text) => {
                    let content = pjson::Value::Arr(vec![pjson::obj([
                        ("type", "text".into()),
                        ("text", text.into()),
                    ])]);
                    Some(mk_response(pjson::obj([
                        ("content", content),
                        ("isError", pjson::Value::Bool(false)),
                    ])))
                }
                Err(err) => {
                    let content = pjson::Value::Arr(vec![pjson::obj([
                        ("type", "text".into()),
                        ("text", err.into()),
                    ])]);
                    Some(mk_response(pjson::obj([
                        ("content", content),
                        ("isError", pjson::Value::Bool(true)),
                    ])))
                }
            }
        }
        _ => Some(mk_error(-32601, &format!("Method not found: {}", method))),
    }
}

fn main() {
    let mut root_arg = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--cd" && i + 1 < args.len() {
            root_arg = PathBuf::from(&args[i + 1]);
            i += 2;
        } else {
            i += 1;
        }
    }

    let cfg = pmem::MemoryConfig::default();
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut writer = stdout.lock();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match pjson::parse(trimmed) {
            Ok(val) => {
                if let Some(resp) = handle_rpc(&val, &root_arg, None, &cfg) {
                    let resp_str = pjson::dumps(&resp);
                    if writeln!(writer, "{}", resp_str).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            }
            Err(_) => {
                let err_resp = pjson::obj([
                    ("jsonrpc", "2.0".into()),
                    ("id", pjson::Value::Null),
                    ("error", pjson::obj([
                        ("code", (-32700i64).into()),
                        ("message", "Parse error".into()),
                    ])),
                ]);
                if writeln!(writer, "{}", pjson::dumps(&err_resp)).is_err() || writer.flush().is_err() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_scratch(name: &str) -> PathBuf {
        if let Ok(v) = std::env::var("PERIDOT_TEST_SCRATCH") {
            let t = v.trim();
            if !t.is_empty() {
                return PathBuf::from(t).join(name);
            }
        }
        #[cfg(windows)]
        if Path::new(r"E:\").is_dir() {
            return PathBuf::from(r"E:\Peridot-scratch\pmem-tests").join(name);
        }
        std::env::temp_dir().join("peridot-cli-tests").join(name)
    }

    #[test]
    fn test_pmem_mcp_rpc_roundtrip() {
        let pid = std::process::id();
        let scratch = test_scratch(&format!("pmem_mcp_test_{pid}"));
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch).unwrap();

        // Initialize pmem in scratch
        let cfg = pmem::MemoryConfig::default();
        let _ = pmem::init(&scratch, &scratch.join("data"), &cfg, false, None).unwrap();

        // 1. Test initialize
        let init_req = pjson::obj([
            ("jsonrpc", "2.0".into()),
            ("id", (1i64).into()),
            ("method", "initialize".into()),
            ("params", pjson::obj([])),
        ]);
        let resp = handle_rpc(&init_req, &scratch, None, &cfg).unwrap();
        if let pjson::Value::Obj(m) = resp {
            assert!(m.contains_key("result"));
            if let Some(pjson::Value::Obj(res)) = m.get("result") {
                assert_eq!(res.get("protocolVersion"), Some(&pjson::Value::Str("2024-11-05".to_string())));
            } else {
                panic!("Expected result obj");
            }
        } else {
            panic!("Expected response obj");
        }

        // 2. Test tools/list
        let list_req = pjson::obj([
            ("jsonrpc", "2.0".into()),
            ("id", (2i64).into()),
            ("method", "tools/list".into()),
            ("params", pjson::obj([])),
        ]);
        let resp = handle_rpc(&list_req, &scratch, None, &cfg).unwrap();
        if let pjson::Value::Obj(m) = resp {
            if let Some(pjson::Value::Obj(res)) = m.get("result") {
                if let Some(pjson::Value::Arr(tools)) = res.get("tools") {
                    assert!(tools.len() >= 6);
                } else {
                    panic!("Expected tools arr");
                }
            } else {
                panic!("Expected result obj");
            }
        }

        // 3. Test peridot_memory_write (verifying origin=parent:claude in ledger)
        let write_req = pjson::obj([
            ("jsonrpc", "2.0".into()),
            ("id", (3i64).into()),
            ("method", "tools/call".into()),
            ("params", pjson::obj([
                ("name", "peridot_memory_write".into()),
                ("arguments", pjson::obj([
                    ("id", "mod_test".into()),
                    ("topic", "Testing MCP Write".into()),
                    ("covers", pjson::Value::Arr(vec![])),
                    ("client", "claude".into()),
                    ("raw_pmd", "---\nid: mod_test\ntopic: Testing MCP Write\norigin: parent:claude\ncovers: []\n---\n\n## Overview\nHello MCP\n".into()),
                    ("budget_cap", (1000i64).into()),
                ])),
            ])),
        ]);
        let resp = handle_rpc(&write_req, &scratch, None, &cfg).unwrap();
        if let pjson::Value::Obj(m) = resp {
            if let Some(pjson::Value::Obj(res)) = m.get("result") {
                assert_eq!(res.get("isError"), Some(&pjson::Value::Bool(false)));
            } else {
                panic!("Expected result obj");
            }
        }

        let entries = pmem::store::read_ledger(&scratch.join(".peridot").join("memory")).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "mod_test");
        assert_eq!(entries[0].origin, "parent:claude");

        // 4. Test peridot_memory_recall round-trip (G11)
        let recall_req = pjson::obj([
            ("jsonrpc", "2.0".into()),
            ("id", (4i64).into()),
            ("method", "tools/call".into()),
            ("params", pjson::obj([
                ("name", "peridot_memory_recall".into()),
                ("arguments", pjson::obj([
                    ("json", pjson::Value::Bool(true)),
                ])),
            ])),
        ]);
        let resp = handle_rpc(&recall_req, &scratch, None, &cfg).unwrap();
        if let pjson::Value::Obj(m) = resp {
            if let Some(pjson::Value::Obj(res)) = m.get("result") {
                assert_eq!(res.get("isError"), Some(&pjson::Value::Bool(false)));
                if let Some(pjson::Value::Arr(content)) = res.get("content") {
                    if let pjson::Value::Obj(c_obj) = &content[0] {
                        if let Some(pjson::Value::Str(text)) = c_obj.get("text") {
                            assert!(text.contains("mod_test"));
                        } else {
                            panic!("Expected text content");
                        }
                    }
                }
            } else {
                panic!("Expected result obj");
            }
        }

        let _ = fs::remove_dir_all(&scratch);
    }

    #[test]
    fn test_negative_budget_does_not_wrap() {
        let pid = std::process::id();
        let scratch = test_scratch(&format!("pmem_mcp_neg_{pid}"));
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch).unwrap();
        let cfg = pmem::MemoryConfig::default();
        let _ = pmem::init(&scratch, &scratch.join("data"), &cfg, false, None).unwrap();

        let recall_req = pjson::obj([
            ("jsonrpc", "2.0".into()),
            ("id", (9i64).into()),
            ("method", "tools/call".into()),
            ("params", pjson::obj([
                ("name", "peridot_memory_recall".into()),
                ("arguments", pjson::obj([
                    ("query", "init".into()),
                    ("budget", (-1i64).into()),
                ])),
            ])),
        ]);
        let resp = handle_rpc(&recall_req, &scratch, None, &cfg).unwrap();
        if let pjson::Value::Obj(m) = resp {
            assert!(m.get("result").is_some());
        }
        let _ = fs::remove_dir_all(&scratch);
    }
}
