// Engineered by uncoalesced
//! Integration tests for process-based read-only subagents and TaskGraph DAG orchestration.

use pjson::{obj, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
struct RecordedChat {
    user_prompt: String,
    tool_names: Vec<String>,
    start_ms: u128,
    end_ms: u128,
}

struct MockServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    health_count: Arc<AtomicUsize>,
    max_in_flight: Arc<AtomicUsize>,
    chats: Arc<Mutex<Vec<RecordedChat>>>,
}

impl MockServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&str, usize, &Value) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let health_count = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let call_seq = Arc::new(AtomicUsize::new(0));
        let chats = Arc::new(Mutex::new(Vec::new()));
        let started_at = Instant::now();
        let handler = Arc::new(handler);

        let stop_c = Arc::clone(&stop);
        let health_c = Arc::clone(&health_count);
        let in_flight_c = Arc::clone(&in_flight);
        let max_in_flight_c = Arc::clone(&max_in_flight);
        let seq_c = Arc::clone(&call_seq);
        let chats_c = Arc::clone(&chats);

        let accept_thread = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while let Ok((mut stream, _)) = listener.accept() {
                if stop_c.load(Ordering::SeqCst) {
                    break;
                }
                let h = Arc::clone(&handler);
                let health = Arc::clone(&health_c);
                let inf = Arc::clone(&in_flight_c);
                let max_inf = Arc::clone(&max_in_flight_c);
                let seq = Arc::clone(&seq_c);
                let rec = Arc::clone(&chats_c);
                workers.push(std::thread::spawn(move || {
                    handle_conn(
                        &mut stream,
                        started_at,
                        &*h,
                        &health,
                        &inf,
                        &max_inf,
                        &seq,
                        &rec,
                    );
                }));
            }
            for w in workers {
                let _ = w.join();
            }
        });

        Self {
            addr,
            stop,
            accept_thread: Some(accept_thread),
            health_count,
            max_in_flight,
            chats,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_conn<F>(
    stream: &mut TcpStream,
    started_at: Instant,
    handler: &F,
    health_count: &AtomicUsize,
    in_flight: &AtomicUsize,
    max_in_flight: &AtomicUsize,
    call_seq: &AtomicUsize,
    chats: &Mutex<Vec<RecordedChat>>,
) where
    F: Fn(&str, usize, &Value) -> (u16, String),
{
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let (head, body_start) = loop {
        let Ok(n) = stream.read(&mut tmp) else { return };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break (String::from_utf8_lossy(&buf[..pos]).into_owned(), pos + 4);
        }
    };

    let req_line = head.lines().next().unwrap_or("");
    if req_line.starts_with("GET /health ") {
        health_count.fetch_add(1, Ordering::SeqCst);
        let body = r#"{"status":"ok"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    let content_len: usize = head
        .lines()
        .find_map(|l| {
            let lower = l.to_ascii_lowercase();
            lower
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse().ok())
        })
        .unwrap_or(0);
    while buf.len() < body_start + content_len {
        let Ok(n) = stream.read(&mut tmp) else { return };
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body_raw = String::from_utf8_lossy(&buf[body_start..body_start + content_len]).into_owned();
    let body_val = pjson::parse(&body_raw).unwrap_or(Value::Null);

    let user_prompt = body_val
        .get("messages")
        .and_then(|m| m.as_arr())
        .and_then(|arr| {
            arr.iter()
                .rev()
                .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
                .and_then(|m| m.get("content").and_then(|c| c.as_str()))
        })
        .unwrap_or("")
        .to_string();

    let tool_names: Vec<String> = body_val
        .get("tools")
        .and_then(|t| t.as_arr())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    t.get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|n| n.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();

    let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
    loop {
        let prev = max_in_flight.load(Ordering::SeqCst);
        if cur <= prev
            || max_in_flight
                .compare_exchange(prev, cur, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            break;
        }
    }

    let start_ms = started_at.elapsed().as_millis();
    let idx = call_seq.fetch_add(1, Ordering::SeqCst);
    let (status, payload) = handler(&user_prompt, idx, &body_val);
    let end_ms = started_at.elapsed().as_millis();
    in_flight.fetch_sub(1, Ordering::SeqCst);

    chats.lock().unwrap().push(RecordedChat {
        user_prompt,
        tool_names,
        start_ms,
        end_ms,
    });

    let body = if (200..300).contains(&status) {
        pjson::dumps(&obj([
            ("id", "chatcmpl-mock".into()),
            ("object", "chat.completion".into()),
            (
                "choices",
                Value::Arr(vec![obj([
                    ("index", Value::Int(0)),
                    (
                        "message",
                        obj([
                            ("role", "assistant".into()),
                            ("content", payload.into()),
                        ]),
                    ),
                    ("finish_reason", "stop".into()),
                ])]),
            ),
            (
                "usage",
                obj([
                    ("prompt_tokens", Value::Int(12)),
                    ("completion_tokens", Value::Int(6)),
                ]),
            ),
        ]))
    } else {
        payload
    };

    let resp = format!(
        "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

struct TestEnv {
    dir: PathBuf,
    home: PathBuf,
    scratch: PathBuf,
    cfg_path: PathBuf,
}

impl TestEnv {
    fn new(name: &str, cfg_toml: &str) -> Self {
        let dir = tools::test_scratch_dir(name);
        let _ = fs::remove_dir_all(&dir);
        let home = dir.join("prdt-home");
        let scratch = dir.join("scratch");
        let work = dir.join("work");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&scratch).unwrap();
        fs::create_dir_all(&work).unwrap();
        let cfg_path = home.join("config.toml");
        fs::write(&cfg_path, cfg_toml).unwrap();
        Self {
            dir,
            home,
            scratch,
            cfg_path,
        }
    }

    fn work_dir(&self) -> PathBuf {
        self.dir.join("work")
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_peridot"));
        c.args(args)
            .env("PERIDOT_HOME", &self.home)
            .env("PERIDOT_CLI_CONFIG", &self.cfg_path)
            .env("PERIDOT_CLI_SCRATCH", &self.scratch)
            .env_remove("PERIDOT_SUBAGENT_DEPTH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn parallel_researchers_then_architect_dag() {
    let server = MockServer::start(|prompt, _, _| {
        if prompt.starts_with("research-") {
            std::thread::sleep(Duration::from_millis(250));
            // Appended task guidance has newlines, which this hand-built JSON cannot hold.
            let tag = prompt.split("\n\n<task_guidance>").next().unwrap_or("").trim();
            (200, format!("{{\"finding\": \"{tag}\"}}"))
        } else if prompt.starts_with("architect") {
            (200, r#"{"plan": "merged"}"#.to_string())
        } else {
            (500, r#"{"error":{"message":"unexpected prompt"}}"#.to_string())
        }
    });

    let env = TestEnv::new(
        "pcli_subagents_parallel_dag",
        "[models.roles]\nplanner = \"anthropic:claude-opus-5-5\"\n[sessions]\nenabled = false\n",
    );
    let url = server.url();
    let graph = obj([(
        "tasks",
        Value::Arr(vec![
            obj([
                ("id", "r1".into()),
                ("role", "researcher".into()),
                ("prompt", "research-1".into()),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
                ("required_keys", pjson::strs(&["finding".into()])),
            ]),
            obj([
                ("id", "r2".into()),
                ("role", "researcher".into()),
                ("prompt", "research-2".into()),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
                ("required_keys", pjson::strs(&["finding".into()])),
            ]),
            obj([
                ("id", "r3".into()),
                ("role", "researcher".into()),
                ("prompt", "research-3".into()),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
                ("required_keys", pjson::strs(&["finding".into()])),
            ]),
            obj([
                ("id", "arch".into()),
                ("role", "architect".into()),
                ("prompt", "architect synthesize".into()),
                ("deps", pjson::strs(&["r1".into(), "r2".into(), "r3".into()])),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
                ("required_keys", pjson::strs(&["plan".into()])),
            ]),
        ]),
    )]);
    let graph_path = env.dir.join("graph.json");
    fs::write(&graph_path, pjson::dumps(&graph)).unwrap();

    let out = env
        .cmd(&[
            "run",
            graph_path.to_str().unwrap(),
            "--cd",
            env.work_dir().to_str().unwrap(),
            "--max-concurrency",
            "3",
            "--json",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout={stdout}\nstderr={stderr}");

    let parsed = pjson::parse(&stdout).unwrap();
    assert_eq!(parsed.get("ok").map(|v| v.truthy()), Some(true));
    assert_eq!(parsed.get("succeeded").and_then(|v| v.as_int()), Some(4));
    assert_eq!(parsed.get("failed").and_then(|v| v.as_int()), Some(0));

    let chats = server.chats.lock().unwrap();
    assert_eq!(chats.len(), 4);
    assert!(
        server.max_in_flight.load(Ordering::SeqCst) >= 2,
        "expected parallel researcher execution"
    );

    let max_researcher_end = chats
        .iter()
        .filter(|c| c.user_prompt.starts_with("research-"))
        .map(|c| c.end_ms)
        .max()
        .unwrap();
    let arch_chat = chats
        .iter()
        .find(|c| c.user_prompt.starts_with("architect"))
        .unwrap();
    assert!(
        arch_chat.start_ms >= max_researcher_end,
        "architect started at {}ms before researchers finished at {}ms",
        arch_chat.start_ms,
        max_researcher_end
    );
    assert!(arch_chat.user_prompt.contains("[upstream_results]"));
    assert!(arch_chat.user_prompt.contains("research-1"));
    assert!(arch_chat.user_prompt.contains("research-2"));
    assert!(arch_chat.user_prompt.contains("research-3"));

    for c in chats.iter() {
        assert!(!c.tool_names.iter().any(|t| t == "delegate" || t == "local_model"));
        assert!(c.tool_names.iter().any(|t| t == "read"));
    }
}

#[test]
fn child_failure_blocks_only_dependent_and_allows_sibling() {
    let server = MockServer::start(|prompt, _, _| {
        if prompt.contains("boom") {
            (500, r#"{"error":{"message":"mock upstream 500"}}"#.to_string())
        } else {
            (200, r#"{"status":"sibling-ok"}"#.to_string())
        }
    });

    let env = TestEnv::new("pcli_subagents_fail_isolation", "[sessions]\nenabled = false\n");
    let url = server.url();
    let graph = obj([(
        "tasks",
        Value::Arr(vec![
            obj([
                ("id", "bad".into()),
                ("role", "researcher".into()),
                ("prompt", "boom".into()),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
            ]),
            obj([
                ("id", "blocked".into()),
                ("role", "architect".into()),
                ("prompt", "should not run".into()),
                ("deps", pjson::strs(&["bad".into()])),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
            ]),
            obj([
                ("id", "sibling".into()),
                ("role", "researcher".into()),
                ("prompt", "healthy sibling".into()),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
                ("required_keys", pjson::strs(&["status".into()])),
            ]),
        ]),
    )]);
    let graph_path = env.dir.join("graph.json");
    fs::write(&graph_path, pjson::dumps(&graph)).unwrap();

    let out = env
        .cmd(&[
            "run",
            graph_path.to_str().unwrap(),
            "--cd",
            env.work_dir().to_str().unwrap(),
            "--max-concurrency",
            "2",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(!out.status.success(), "expected non-zero exit when a task failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = pjson::parse(&stdout).unwrap();
    assert_eq!(parsed.get("ok").map(|v| v.truthy()), Some(false));
    assert_eq!(parsed.get("succeeded").and_then(|v| v.as_int()), Some(1));
    assert_eq!(parsed.get("failed").and_then(|v| v.as_int()), Some(2));

    let tasks = parsed.get("tasks").and_then(|v| v.as_arr()).unwrap();
    let find_task = |id: &str| tasks.iter().find(|t| t.get("id").and_then(|x| x.as_str()) == Some(id)).unwrap();

    let bad = find_task("bad");
    assert_eq!(bad.get("status").and_then(|x| x.as_str()), Some("failed"));
    assert!(bad.get("error").and_then(|x| x.as_str()).unwrap().contains("500"));

    let blocked = find_task("blocked");
    assert_eq!(blocked.get("status").and_then(|x| x.as_str()), Some("failed"));
    assert_eq!(
        blocked.get("error").and_then(|x| x.as_str()),
        Some("blocked by failed dependency 'bad'")
    );

    let sibling = find_task("sibling");
    assert_eq!(sibling.get("status").and_then(|x| x.as_str()), Some("done"));
    assert_eq!(
        sibling
            .get("output")
            .and_then(|o| o.get("status"))
            .and_then(|x| x.as_str()),
        Some("sibling-ok")
    );
}

#[test]
fn bad_json_triggers_single_retry_and_succeeds() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_c = Arc::clone(&attempts);
    let server = MockServer::start(move |prompt, _, _| {
        let n = attempts_c.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            (200, "not valid json at all".to_string())
        } else {
            assert!(
                prompt.contains("[retry_note]") && prompt.contains("invalid JSON output"),
                "expected retry prompt with parse error, got: {prompt}"
            );
            (200, "```json\n{\"summary\":\"ok\",\"findings\":[\"f1\"]}\n```".to_string())
        }
    });

    let env = TestEnv::new("pcli_subagents_retry", "[sessions]\nenabled = false\n");
    let url = server.url();
    let graph = obj([(
        "tasks",
        Value::Arr(vec![obj([
            ("id", "check".into()),
            ("role", "researcher".into()),
            ("prompt", "analyze code".into()),
            ("provider", "llama-server".into()),
            ("base_url", url.as_str().into()),
            ("required_keys", pjson::strs(&["summary".into(), "findings".into()])),
        ])]),
    )]);

    let mut child = env
        .cmd(&[
            "run",
            "-",
            "--cd",
            env.work_dir().to_str().unwrap(),
            "--json",
        ])
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(pjson::dumps(&graph).as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout={stdout}\nstderr={stderr}");

    let parsed = pjson::parse(&stdout).unwrap();
    let task = &parsed.get("tasks").unwrap().as_arr().unwrap()[0];
    assert_eq!(task.get("status").and_then(|x| x.as_str()), Some("done"));
    assert_eq!(task.get("attempts").and_then(|x| x.as_int()), Some(2));
    assert_eq!(
        task.get("output")
            .and_then(|o| o.get("summary"))
            .and_then(|x| x.as_str()),
        Some("ok")
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[test]
fn cyclic_graph_fails_before_spawning_any_child() {
    let server = MockServer::start(|_, _, _| (200, "{}".to_string()));
    let env = TestEnv::new("pcli_subagents_cycle", "[sessions]\nenabled = false\n");
    let url = server.url();
    let graph = obj([(
        "tasks",
        Value::Arr(vec![
            obj([
                ("id", "a".into()),
                ("prompt", "task a".into()),
                ("deps", pjson::strs(&["b".into()])),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
            ]),
            obj([
                ("id", "b".into()),
                ("prompt", "task b".into()),
                ("deps", pjson::strs(&["a".into()])),
                ("provider", "llama-server".into()),
                ("base_url", url.as_str().into()),
            ]),
        ]),
    )]);
    let graph_path = env.dir.join("cycle.json");
    fs::write(&graph_path, pjson::dumps(&graph)).unwrap();

    let out = env
        .cmd(&[
            "run",
            graph_path.to_str().unwrap(),
            "--cd",
            env.work_dir().to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = pjson::parse(&stdout).unwrap();
    assert_eq!(parsed.get("type").and_then(|x| x.as_str()), Some("error"));
    assert!(parsed.get("message").and_then(|x| x.as_str()).unwrap().contains("cycle"));
    assert_eq!(server.health_count.load(Ordering::SeqCst), 0);
    assert_eq!(server.chats.lock().unwrap().len(), 0);
}

#[test]
fn depth_guard_blocks_run_and_strips_delegate_tools_in_exec() {
    let server = MockServer::start(|_, _, _| (200, "done".to_string()));
    let env = TestEnv::new(
        "pcli_subagents_depth",
        "[models.roles]\nplanner = \"anthropic:claude-opus-5-5\"\n[sessions]\nenabled = false\n",
    );
    let url = server.url();
    let graph = obj([(
        "tasks",
        Value::Arr(vec![obj([
            ("id", "a".into()),
            ("prompt", "hello".into()),
            ("provider", "llama-server".into()),
            ("base_url", url.as_str().into()),
        ])]),
    )]);
    let graph_path = env.dir.join("graph.json");
    fs::write(&graph_path, pjson::dumps(&graph)).unwrap();

    // 1) `peridot run` with PERIDOT_SUBAGENT_DEPTH=1 refuses immediately without spawning children.
    let run_out = env
        .cmd(&[
            "run",
            graph_path.to_str().unwrap(),
            "--cd",
            env.work_dir().to_str().unwrap(),
            "--json",
        ])
        .env("PERIDOT_SUBAGENT_DEPTH", "1")
        .output()
        .unwrap();
    assert!(!run_out.status.success());
    let run_json = pjson::parse(&String::from_utf8_lossy(&run_out.stdout)).unwrap();
    assert!(
        run_json
            .get("message")
            .and_then(|x| x.as_str())
            .unwrap()
            .contains("subagent recursion depth exceeded")
    );
    assert_eq!(server.chats.lock().unwrap().len(), 0);

    // 2) `peridot exec` without --no-delegate & depth=0 DOES offer `delegate` when planner role exists.
    let exec_normal = env
        .cmd(&[
            "exec",
            "--json",
            "--mode",
            "read-only",
            "--provider",
            "llama-server",
            "--base-url",
            &url,
            "--cd",
            env.work_dir().to_str().unwrap(),
            "check",
        ])
        .output()
        .unwrap();
    assert!(exec_normal.status.success());

    // 3) `peridot exec` with PERIDOT_SUBAGENT_DEPTH=1 strips `delegate` and `local_model`.
    let exec_depth1 = env
        .cmd(&[
            "exec",
            "--json",
            "--mode",
            "read-only",
            "--provider",
            "llama-server",
            "--base-url",
            &url,
            "--cd",
            env.work_dir().to_str().unwrap(),
            "check",
        ])
        .env("PERIDOT_SUBAGENT_DEPTH", "1")
        .output()
        .unwrap();
    assert!(exec_depth1.status.success());

    // 4) `peridot exec --no-delegate` with depth=0 strips `delegate` and `local_model`.
    let exec_flag = env
        .cmd(&[
            "exec",
            "--json",
            "--mode",
            "read-only",
            "--no-delegate",
            "--provider",
            "llama-server",
            "--base-url",
            &url,
            "--cd",
            env.work_dir().to_str().unwrap(),
            "check",
        ])
        .output()
        .unwrap();
    assert!(exec_flag.status.success());

    let chats = server.chats.lock().unwrap();
    assert_eq!(chats.len(), 3);
    assert!(chats[0].tool_names.iter().any(|t| t == "delegate"));
    assert!(!chats[1].tool_names.iter().any(|t| t == "delegate" || t == "local_model"));
    assert!(!chats[2].tool_names.iter().any(|t| t == "delegate" || t == "local_model"));
}
