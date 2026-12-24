//! JSONL session files. Format: `docs/SESSIONS.md`.
//!
//! One file per session, `<dir>/<id>.jsonl`. Every line is one entry
//! `{"id":"eN","parent":"eM"|null,"type":..,"provider":..,...}`; the first is `meta`.
//! The conversation is the chain from a leaf back through `parent` to `meta`, so appending
//! with an older parent makes a branch and nothing is ever rewritten.

use llm::{Message, ToolResult};
use pjson::{obj, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static ID_SEQ: AtomicU32 = AtomicU32::new(0);

#[derive(Debug)]
pub struct Session {
    pub id: String,
    path: PathBuf,
    provider: String,
    /// Entry new lines hang off.
    last: String,
    next: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Session ids become file names: lowercase hex and '-' only, so `--resume` can't name a path.
pub fn check_id(id: &str) -> Result<(), String> {
    if !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c) || c == '-') {
        Ok(())
    } else {
        Err(format!("bad session id '{id}'"))
    }
}

/// Mint a fresh `<hex_secs>-<4hex>` identifier for sessions and checkpoint groups.
pub fn mint_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{:04x}", now(), (nanos as u32 ^ std::process::id() ^ seq) & 0xffff)
}

fn read_entries(path: &Path) -> Result<Vec<Value>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", tools::show(path)))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, l)| pjson::parse(l).map_err(|e| format!("{} line {}: {e}", tools::show(path), i + 1)))
        .collect()
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}

impl Session {
    /// New session file with its `meta` entry.
    pub fn create(dir: &Path, provider: &str, model: &str, cwd: &Path) -> Result<Session, String> {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", tools::show(dir)))?;
        let id = mint_id();
        let mut s = Session { path: dir.join(format!("{id}.jsonl")), id, provider: provider.into(), last: String::new(), next: 1 };
        let meta = obj([
            ("type", "meta".into()),
            ("version", Value::Int(2)),
            ("model", model.into()),
            ("cwd", tools::show(cwd).into()),
            ("time", Value::Int(now() as i64)),
        ]);
        // Fail on an id clash instead of adding a second `meta` to someone else's file.
        OpenOptions::new().write(true).create_new(true).open(&s.path).map_err(|e| format!("{}: {e}", tools::show(&s.path)))?;
        s.write(meta, None)?;
        Ok(s)
    }

    /// Open `<id>` (continue from the last entry) or `<id>@<entry>` (branch from that entry).
    /// Returns the conversation so far. `raw` provider content is dropped from entries made
    /// by a different provider: thinking blocks and signatures only replay to their own API.
    pub fn open(dir: &Path, spec: &str, provider: &str) -> Result<(Session, Vec<Message>), String> {
        let (id, at) = match spec.split_once('@') {
            Some((i, e)) => (i, Some(e)),
            None => (spec, None),
        };
        check_id(id)?;
        let path = dir.join(format!("{id}.jsonl"));
        let entries = read_entries(&path)?;
        let by_id: HashMap<&str, &Value> = entries.iter().filter_map(|e| Some((str_of(e, "id")?, e))).collect();
        let leaf = match at {
            Some(e) => e.to_string(),
            None => entries.last().and_then(|e| str_of(e, "id")).ok_or("empty session file")?.to_string(),
        };
        let mut chain = Vec::new();
        let mut cur = Some(leaf.as_str());
        while let Some(c) = cur {
            let e = by_id.get(c).ok_or(format!("session {id} has no entry '{c}'"))?;
            if chain.len() > entries.len() {
                return Err(format!("session {id}: parent loop"));
            }
            chain.push(*e);
            cur = str_of(e, "parent");
        }
        let mut msgs = Vec::new();
        for e in chain.iter().rev().filter(|e| {
            !matches!(str_of(e, "type"), Some("meta" | "assistant_attempt"))
        }) {
            let mut m = Message::from_json(e).map_err(|err| format!("session {id}: {err}"))?;
            if let Message::Assistant { text, tool_calls, raw } = &mut m {
                if str_of(e, "provider") != Some(provider) {
                    *raw = None;
                }
                if text.is_empty() && tool_calls.is_empty() && raw.is_none() {
                    continue;
                }
            }
            msgs.push(m);
        }
        // A chain that ends on tool calls (run interrupted, or `@entry` picked there) has no
        // results; every API rejects that, so close them as errors. Not written to the file.
        if let Some(Message::Assistant { tool_calls, .. }) = msgs.last() {
            if !tool_calls.is_empty() {
                let results = tool_calls
                    .iter()
                    .map(|c| ToolResult { id: c.id.clone(), name: c.name.clone(), content: "interrupted: no result recorded".into(), is_error: true })
                    .collect();
                msgs.push(Message::ToolResults(results));
            }
        }
        let next = entries.iter().filter_map(|e| str_of(e, "id")?.strip_prefix('e')?.parse::<u64>().ok()).max().unwrap_or(0) + 1;
        Ok((Session { id: id.into(), path, provider: provider.into(), last: leaf, next }, msgs))
    }

    pub fn append(&mut self, m: &Message) -> Result<(), String> {
        let parent = self.last.clone();
        self.write(m.to_json(), Some(&parent))
    }

    /// Record an uncommitted or failed model attempt (`session.v2.jsonl` invariant:
    /// logged for auditability, skipped when projecting model-visible conversation history).
    pub fn append_attempt(&mut self, reason: &str, text: &str) -> Result<(), String> {
        let parent = self.last.clone();
        self.write(
            obj([
                ("type", "assistant_attempt".into()),
                ("reason", reason.into()),
                ("text", text.into()),
            ]),
            Some(&parent),
        )
    }

    fn write(&mut self, mut v: Value, parent: Option<&str>) -> Result<(), String> {
        // Another run may have appended since we opened: ids follow the file's line count.
        // shortcut: two processes writing the same instant can still clash; add a lock file if that shows up.
        let lines = fs::read(&self.path).map(|b| b.iter().filter(|&&c| c == b'\n').count() as u64).unwrap_or(0);
        self.next = self.next.max(lines + 1);
        let id = format!("e{}", self.next);
        v.set("id", id.as_str().into());
        v.set("parent", parent.map(Value::from).unwrap_or(Value::Null));
        v.set("provider", self.provider.as_str().into());
        let mut f = OpenOptions::new().create(true).append(true).open(&self.path).map_err(|e| format!("{}: {e}", tools::show(&self.path)))?;
        writeln!(f, "{}", pjson::dumps(&v)).map_err(|e| format!("{}: {e}", tools::show(&self.path)))?;
        self.last = id;
        self.next += 1;
        Ok(())
    }
}

/// One line of `peridot sessions`.
#[derive(Debug, PartialEq)]
pub struct Summary {
    pub id: String,
    pub time: u64,
    pub entries: usize,
    pub first_prompt: String,
}

/// Sessions in `dir`, newest first. Unreadable files are skipped.
pub fn list(dir: &Path) -> Vec<Summary> {
    let mut out: Vec<Summary> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let p = f.path();
            let id = p.file_stem()?.to_str()?.to_string();
            if p.extension()? != "jsonl" || check_id(&id).is_err() {
                return None;
            }
            let entries = read_entries(&p).ok()?;
            let time = entries.first().and_then(|e| e.get("time")).and_then(|t| t.as_int()).unwrap_or(0).max(0) as u64;
            let first_prompt = entries
                .iter()
                .find(|e| str_of(e, "type") == Some("user"))
                .and_then(|e| str_of(e, "text"))
                .map(|t| crate::prompts::strip_guidance(t).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect())
                .unwrap_or_default();
            Some(Summary { id, time, entries: entries.len(), first_prompt })
        })
        .collect();
    out.sort_by(|a, b| b.time.cmp(&a.time).then(b.id.cmp(&a.id)));
    out
}

/// `YYYY-MM-DD HH:MM` UTC from unix seconds (civil-from-days, no date crate).
pub fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm::ToolCall;

    fn dir(name: &str) -> PathBuf {
        let d = tools::test_scratch_dir(name);
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn asst(text: &str, raw: Option<&str>) -> Message {
        Message::Assistant { text: text.into(), tool_calls: vec![], raw: raw.map(|r| pjson::parse(r).unwrap()) }
    }

    #[test]
    fn create_append_resume_and_branch() {
        let d = dir("sessions");
        let mut s = Session::create(&d, "anthropic", "claude-opus-5-5", &d).unwrap();
        s.append(&Message::User("first question".into())).unwrap(); // e2
        s.append(&asst("one", Some(r#"[{"type":"thinking","signature":"sig"}]"#))).unwrap(); // e3
        s.append(&Message::User("second".into())).unwrap(); // e4
        s.append(&asst("two", None)).unwrap(); // e5

        // continue from the leaf, same provider: raw kept
        let (mut r, msgs) = Session::open(&d, &s.id, "anthropic").unwrap();
        assert_eq!(msgs.len(), 4);
        assert!(matches!(&msgs[1], Message::Assistant { raw: Some(_), .. }));
        // other provider: raw dropped, text kept
        let (_, other) = Session::open(&d, &s.id, "gemini").unwrap();
        assert_eq!(other[1], asst("one", None));

        // branch from e3: the chain stops there, new lines hang off it
        let (mut b, msgs) = Session::open(&d, &format!("{}@e3", s.id), "anthropic").unwrap();
        assert_eq!(msgs.len(), 2);
        b.append(&Message::User("other way".into())).unwrap(); // e6, parent e3
        let (_, branched) = Session::open(&d, &s.id, "anthropic").unwrap(); // leaf is e6 now
        assert_eq!(branched.last(), Some(&Message::User("other way".into())));
        assert_eq!(branched.len(), 3);
        r.append(&asst("late", None)).unwrap(); // r's leaf was e5: e7 continues the old line
        let (_, main) = Session::open(&d, &format!("{}@e7", s.id), "anthropic").unwrap();
        assert_eq!(main.len(), 5);

        let l = list(&d);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].first_prompt.as_str(), l[0].entries), ("first question", 7));
    }

    #[test]
    fn bad_ids_and_entries_are_refused() {
        let d = dir("sessions-bad");
        assert!(Session::open(&d, "../x", "openai").unwrap_err().contains("bad session id"));
        assert!(Session::open(&d, r"..\..\x", "openai").is_err());
        let mut s = Session::create(&d, "openai", "m", &d).unwrap();
        s.append(&Message::User("go".into())).unwrap();
        s.append(&Message::Assistant { text: "".into(), tool_calls: vec![ToolCall { id: "1".into(), name: "ls".into(), args: Value::Null }], raw: None }).unwrap();
        assert!(Session::open(&d, &format!("{}@e9", s.id), "openai").unwrap_err().contains("no entry 'e9'"));
        // chain ends on a tool call with no result: closed as an error so the API accepts it
        let (_, msgs) = Session::open(&d, &s.id, "openai").unwrap();
        match msgs.last().unwrap() {
            Message::ToolResults(rs) => assert!(rs[0].is_error && rs[0].id == "1" && rs[0].content.starts_with("interrupted")),
            m => panic!("{m:?}"),
        }
        assert_eq!(msgs.len(), 3);
        assert!(list(&dir("sessions-none")).is_empty());
    }

    #[test]
    fn utc_dates() {
        assert_eq!(utc(0), "1970-01-01 00:00");
        assert_eq!(utc(1_796_860_800), "2026-12-10 00:00");
        assert_eq!(utc(951_782_400 + 3_661), "2000-02-29 01:01");
    }

    #[test]
    fn empty_assistant_entries_are_skipped_on_replay() {
        let d = dir("sessions-empty-asst");
        let mut s = Session::create(&d, "anthropic", "claude-opus-5-5", &d).unwrap();
        s.append(&Message::User("hi".into())).unwrap();
        s.append(&asst("", None)).unwrap();
        s.append(&Message::User("next".into())).unwrap();
        let (_, msgs) = Session::open(&d, &s.id, "anthropic").unwrap();
        assert_eq!(msgs, vec![Message::User("hi".into()), Message::User("next".into())]);
    }

    #[test]
    fn session_v2_attempt_vs_commit_and_v1_compat() {
        let d = dir("sessions-v2-compat");
        // Write a v2 session with an uncommitted attempt.
        let mut s = Session::create(&d, "openai", "gpt-5", &d).unwrap();
        s.append(&Message::User("hello".into())).unwrap();
        s.append_attempt("timeout", "partial draft").unwrap();
        s.append(&asst("final answer", None)).unwrap();
        let raw_v2 = fs::read_to_string(&s.path).unwrap();
        assert!(raw_v2.contains(r#""version":2"#), "raw: {raw_v2}");
        assert!(raw_v2.contains(r#""type":"assistant_attempt""#), "raw: {raw_v2}");
        let (_, msgs) = Session::open(&d, &s.id, "openai").unwrap();
        assert_eq!(msgs.len(), 2, "attempt must be hidden from model-visible replay");

        // Write a legacy v1 session (no version field) and verify open() reads it cleanly.
        let v1_id = "deadbeef-0001";
        let v1_path = d.join(format!("{v1_id}.jsonl"));
        fs::write(
            &v1_path,
            concat!(
                r#"{"cwd":".","id":"e1","model":"m","parent":null,"provider":"openai","time":1,"type":"meta"}"#, "\n",
                r#"{"id":"e2","parent":"e1","provider":"openai","text":"old q","type":"user"}"#, "\n",
            ),
        )
        .unwrap();
        let (_, v1_msgs) = Session::open(&d, v1_id, "openai").unwrap();
        assert_eq!(v1_msgs, vec![Message::User("old q".into())]);
    }
}
