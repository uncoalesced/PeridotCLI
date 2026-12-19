// Engineered by uncoalesced
//! Integration tests for `peridot arena` isolated git worktree benchmarking.

use pjson::{obj, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

struct MockServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    chat_count: Arc<AtomicUsize>,
}

impl MockServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&Value, &AtomicBool) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let chat_count = Arc::new(AtomicUsize::new(0));
        let handler = Arc::new(handler);

        let stop_c = Arc::clone(&stop);
        let chat_c = Arc::clone(&chat_count);

        let accept_thread = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while let Ok((mut stream, _)) = listener.accept() {
                if stop_c.load(Ordering::SeqCst) {
                    break;
                }
                let h = Arc::clone(&handler);
                let stop_w = Arc::clone(&stop_c);
                let chats = Arc::clone(&chat_c);
                workers.push(std::thread::spawn(move || {
                    handle_conn(&mut stream, &*h, &stop_w, &chats);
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
            chat_count,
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

fn handle_conn<F>(
    stream: &mut TcpStream,
    handler: &F,
    stop: &AtomicBool,
    chat_count: &AtomicUsize,
) where
    F: Fn(&Value, &AtomicBool) -> (u16, String),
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
    let body_raw =
        String::from_utf8_lossy(&buf[body_start..body_start + content_len]).into_owned();
    let body_val = pjson::parse(&body_raw).unwrap_or(Value::Null);

    chat_count.fetch_add(1, Ordering::SeqCst);
    let (status, body) = handler(&body_val, stop);
    let resp = format!(
        "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn chat_text_response(text: &str, prompt_tokens: i64, completion_tokens: i64) -> String {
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
                        ("content", text.into()),
                    ]),
                ),
                ("finish_reason", "stop".into()),
            ])]),
        ),
        (
            "usage",
            obj([
                ("prompt_tokens", Value::Int(prompt_tokens)),
                ("completion_tokens", Value::Int(completion_tokens)),
            ]),
        ),
    ]))
}

fn chat_edit_tool_call_response(path: &str, old_text: &str, new_text: &str) -> String {
    let args = pjson::dumps(&obj([
        ("path", path.into()),
        ("old_text", old_text.into()),
        ("new_text", new_text.into()),
    ]));
    pjson::dumps(&obj([
        ("id", "chatcmpl-tool".into()),
        ("object", "chat.completion".into()),
        (
            "choices",
            Value::Arr(vec![obj([
                ("index", Value::Int(0)),
                (
                    "message",
                    obj([
                        ("role", "assistant".into()),
                        ("content", Value::Null),
                        (
                            "tool_calls",
                            Value::Arr(vec![obj([
                                ("id", "call_1".into()),
                                ("type", "function".into()),
                                (
                                    "function",
                                    obj([
                                        ("name", "edit".into()),
                                        ("arguments", args.into()),
                                    ]),
                                ),
                            ])]),
                        ),
                    ]),
                ),
                ("finish_reason", "tool_calls".into()),
            ])]),
        ),
        (
            "usage",
            obj([
                ("prompt_tokens", Value::Int(10)),
                ("completion_tokens", Value::Int(5)),
            ]),
        ),
    ]))
}

fn has_tool_result(body_val: &Value) -> bool {
    body_val
        .get("messages")
        .and_then(|m| m.as_arr())
        .is_some_and(|arr| {
            arr.iter()
                .any(|m| m.get("role").and_then(|r| r.as_str()) == Some("tool"))
        })
}

fn verify_pass_cmd() -> &'static str {
    #[cfg(windows)]
    {
        r#"findstr /C:"PASS" status.txt >NUL"#
    }
    #[cfg(not(windows))]
    {
        "grep -q PASS status.txt"
    }
}

fn git_ok(dir: &Path, args: &[&str]) -> String {
    let dir_s = tools::show(dir);
    let out = Command::new("git")
        .args(["-C", &dir_s])
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: stdout={}, stderr={}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn worktree_count(repo: &Path) -> usize {
    let out = git_ok(repo, &["worktree", "list", "--porcelain"]);
    out.lines().filter(|l| l.starts_with("worktree ")).count()
}

struct ArenaTestEnv {
    dir: PathBuf,
    home: PathBuf,
    scratch: PathBuf,
    repo: PathBuf,
    cfg_path: PathBuf,
}

impl ArenaTestEnv {
    fn new(name: &str, cfg_toml: &str) -> Self {
        let dir = tools::test_scratch_dir(name);
        let _ = fs::remove_dir_all(&dir);
        let home = dir.join("prdt-home");
        let scratch = dir.join("scratch");
        let repo = dir.join("repo");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&scratch).unwrap();
        fs::create_dir_all(&repo).unwrap();
        let cfg_path = home.join("config.toml");
        fs::write(&cfg_path, cfg_toml).unwrap();

        git_ok(&repo, &["init"]);
        git_ok(&repo, &["config", "user.name", "Peridot Arena Test"]);
        git_ok(&repo, &["config", "user.email", "arena@peridot.local"]);
        git_ok(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("status.txt"), "FAIL\n").unwrap();
        git_ok(&repo, &["add", "status.txt"]);
        git_ok(&repo, &["commit", "-m", "initial commit"]);

        Self {
            dir,
            home,
            scratch,
            repo,
            cfg_path,
        }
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

impl Drop for ArenaTestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn arena_ranks_passing_over_failing_writes_diff_and_cleans_worktrees() {
    let pass_server = MockServer::start(|body, _| {
        if has_tool_result(body) {
            (200, chat_text_response("edited to PASS", 12, 6))
        } else {
            (200, chat_edit_tool_call_response("status.txt", "FAIL", "PASS"))
        }
    });
    let fail_server = MockServer::start(|body, _| {
        if has_tool_result(body) {
            (200, chat_text_response("edited to BROKEN", 12, 6))
        } else {
            (
                200,
                chat_edit_tool_call_response("status.txt", "FAIL", "BROKEN"),
            )
        }
    });

    let cfg = format!(
        "[sessions]\nenabled = false\n[verify]\ncommands = \"{}\"\n",
        verify_pass_cmd().replace('"', "\\\"")
    );
    let env = ArenaTestEnv::new("pcli_arena_rank_pass_fail", &cfg);
    let models = format!(
        "llama-server:fail@{};llama-server:pass@{}",
        fail_server.url(),
        pass_server.url()
    );

    let out = env
        .cmd(&[
            "arena",
            "--models",
            &models,
            "--cd",
            env.repo.to_str().unwrap(),
            "update status.txt",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout={stdout}\nstderr={stderr}");

    // Full ranking table must include BOTH models without cherry-picking.
    assert!(stdout.contains("llama-server:pass"), "stdout={stdout}");
    assert!(stdout.contains("llama-server:fail"), "stdout={stdout}");
    assert!(stdout.contains("VERIFIED"), "stdout={stdout}");
    assert!(stdout.contains("FAILED"), "stdout={stdout}");
    assert!(stdout.contains("winner: llama-server:pass"), "stdout={stdout}");

    let diff_line = stdout
        .lines()
        .find(|l| l.starts_with("diff: "))
        .expect("missing diff path line");
    let diff_path = PathBuf::from(diff_line.trim_start_matches("diff: ").trim());
    assert!(diff_path.is_file(), "diff file missing: {}", diff_path.display());
    assert!(
        diff_path.starts_with(&env.scratch),
        "diff written outside scratch dir: {}",
        diff_path.display()
    );
    let diff_text = fs::read_to_string(&diff_path).unwrap();
    assert!(diff_text.contains("-FAIL"), "diff={diff_text}");
    assert!(diff_text.contains("+PASS"), "diff={diff_text}");

    // Without --apply, user repo remains untouched and clean.
    assert_eq!(fs::read_to_string(env.repo.join("status.txt")).unwrap(), "FAIL\n");
    assert!(git_ok(&env.repo, &["status", "--porcelain"]).trim().is_empty());

    // RAII worktree cleanup leaves only the main repo.
    assert_eq!(worktree_count(&env.repo), 1);
    let leftover_wt: Vec<_> = fs::read_dir(&env.scratch)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir() && e.file_name().to_string_lossy().starts_with("arena-"))
        .collect();
    assert!(leftover_wt.is_empty(), "leftover worktree dirs: {leftover_wt:?}");
}

#[test]
fn arena_json_and_apply_flag_modifies_repo_only_when_requested() {
    let pass_server = MockServer::start(|body, _| {
        if has_tool_result(body) {
            (200, chat_text_response("ok", 10, 4))
        } else {
            (200, chat_edit_tool_call_response("status.txt", "FAIL", "PASS"))
        }
    });
    let fail_server = MockServer::start(|body, _| {
        if has_tool_result(body) {
            (200, chat_text_response("nope", 10, 4))
        } else {
            (
                200,
                chat_edit_tool_call_response("status.txt", "FAIL", "NOPE"),
            )
        }
    });

    let cfg = format!(
        "[sessions]\nenabled = false\n[verify]\ncommands = \"{}\"\n",
        verify_pass_cmd().replace('"', "\\\"")
    );
    let env = ArenaTestEnv::new("pcli_arena_apply", &cfg);
    let models = format!(
        "llama-server:fail@{};llama-server:pass@{}",
        fail_server.url(),
        pass_server.url()
    );

    let out = env
        .cmd(&[
            "arena",
            "--models",
            &models,
            "--cd",
            env.repo.to_str().unwrap(),
            "--apply",
            "--json",
            "fix",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout={stdout}\nstderr={stderr}");

    let parsed = pjson::parse(&stdout).unwrap();
    assert_eq!(parsed.get("ok").map(|v| v.truthy()), Some(true));
    assert_eq!(
        parsed.get("winner").and_then(|v| v.as_str()),
        Some("llama-server:pass")
    );
    assert_eq!(parsed.get("applied").map(|v| v.truthy()), Some(true));
    let results = parsed.get("results").and_then(|v| v.as_arr()).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(
        results[0].get("candidate").and_then(|v| v.as_str()),
        Some("llama-server:pass")
    );
    assert_eq!(
        results[1].get("candidate").and_then(|v| v.as_str()),
        Some("llama-server:fail")
    );

    assert_eq!(
        fs::read_to_string(env.repo.join("status.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "PASS\n"
    );
    assert_eq!(worktree_count(&env.repo), 1);
}

#[test]
fn arena_timeout_and_failure_clean_up_all_worktrees() {
    let hang_server = MockServer::start(|_, stop| {
        for _ in 0..100 {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        (200, chat_text_response("late", 5, 1))
    });
    let err_server = MockServer::start(|_, _| {
        (500, r#"{"error":{"message":"mock 500 failure"}}"#.to_string())
    });

    let env = ArenaTestEnv::new("pcli_arena_timeout_cleanup", "[sessions]\nenabled = false\n");
    let models = format!(
        "llama-server:hang@{};llama-server:err@{}",
        hang_server.url(),
        err_server.url()
    );

    let out = env
        .cmd(&[
            "arena",
            "--models",
            &models,
            "--cd",
            env.repo.to_str().unwrap(),
            "--timeout-s",
            "1",
            "--json",
            "do something",
        ])
        .output()
        .unwrap();

    // All candidates failed -> non-zero exit, but still outputs full ranked JSON.
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = pjson::parse(&stdout).unwrap();
    assert_eq!(parsed.get("ok").map(|v| v.truthy()), Some(false));
    let results = parsed.get("results").and_then(|v| v.as_arr()).unwrap();
    assert_eq!(results.len(), 2);

    assert_eq!(worktree_count(&env.repo), 1);
    let leftover_wt: Vec<_> = fs::read_dir(&env.scratch)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir() && e.file_name().to_string_lossy().starts_with("arena-"))
        .collect();
    assert!(leftover_wt.is_empty(), "leftover worktree dirs: {leftover_wt:?}");
}

#[test]
fn arena_dirty_tree_refused_unless_allow_dirty() {
    let s1 = MockServer::start(|_, _| (200, chat_text_response("ok1", 5, 2)));
    let s2 = MockServer::start(|_, _| (200, chat_text_response("ok2", 5, 2)));

    let env = ArenaTestEnv::new("pcli_arena_dirty", "[sessions]\nenabled = false\n");
    fs::write(env.repo.join("status.txt"), "DIRTY_LOCAL\n").unwrap();

    let models = format!("llama-server:m1@{};llama-server:m2@{}", s1.url(), s2.url());

    // 1) Refused without --allow-dirty before spawning any candidates.
    let refused = env
        .cmd(&[
            "arena",
            "--models",
            &models,
            "--cd",
            env.repo.to_str().unwrap(),
            "check",
        ])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let refused_err = String::from_utf8_lossy(&refused.stderr);
    assert!(
        refused_err.contains("uncommitted edits") && refused_err.contains("--allow-dirty"),
        "stderr={refused_err}"
    );
    assert_eq!(s1.chat_count.load(Ordering::SeqCst), 0);
    assert_eq!(s2.chat_count.load(Ordering::SeqCst), 0);

    // 2) Allowed with --allow-dirty, prints warning, and leaves worktrees clean.
    let allowed = env
        .cmd(&[
            "arena",
            "--models",
            &models,
            "--cd",
            env.repo.to_str().unwrap(),
            "--allow-dirty",
            "check",
        ])
        .output()
        .unwrap();
    let allowed_out = String::from_utf8_lossy(&allowed.stdout);
    let allowed_err = String::from_utf8_lossy(&allowed.stderr);
    assert!(
        allowed.status.success(),
        "stdout={allowed_out}\nstderr={allowed_err}"
    );
    assert!(
        allowed_err.contains("warning: workspace has uncommitted edits; arena worktrees check out HEAD"),
        "stderr={allowed_err}"
    );
    assert_eq!(worktree_count(&env.repo), 1);
}

#[test]
fn arena_refuses_inside_subagent() {
    let s1 = MockServer::start(|_, _| (200, chat_text_response("ok1", 5, 2)));
    let s2 = MockServer::start(|_, _| (200, chat_text_response("ok2", 5, 2)));
    let env = ArenaTestEnv::new("pcli_arena_depth", "[sessions]\nenabled = false\n");
    let models = format!("llama-server:m1@{};llama-server:m2@{}", s1.url(), s2.url());

    let out = env
        .cmd(&[
            "arena",
            "--models",
            &models,
            "--cd",
            env.repo.to_str().unwrap(),
            "--json",
            "check",
        ])
        .env("PERIDOT_SUBAGENT_DEPTH", "1")
        .output()
        .unwrap();

    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = pjson::parse(&stdout).unwrap();
    assert_eq!(parsed.get("type").and_then(|v| v.as_str()), Some("error"));
    assert!(
        parsed
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap()
            .contains("arena cannot run inside a subagent")
    );
    assert_eq!(s1.chat_count.load(Ordering::SeqCst), 0);
    assert_eq!(s2.chat_count.load(Ordering::SeqCst), 0);
}
