// Engineered by uncoalesced
//! Code-rendered motion/video helpers (`cinetic`, `OpenVideoHarness`) and strictly
//! opt-in loopback `stable-diffusion.cpp` client (`[media] enabled = true` + `allow_diffusion = true`).

use pjson::{obj, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Check whether diffusion generation is explicitly opted into in config.
pub fn diffusion_enabled(cfg: &BTreeMap<String, String>) -> bool {
    let on = |k: &str| {
        cfg.get(k)
            .map(|v| v.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    };
    on("media.enabled") && on("media.allow_diffusion")
}

/// Guard loopback URL strictly to `http://127.0.0.1:<port>` (never LAN or remote hosts).
pub fn parse_loopback_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .trim()
        .strip_prefix("http://")
        .ok_or_else(|| format!("media loopback URL must start with http://127.0.0.1: '{url}'"))?;
    let (host_port, path) = match rest.split_once('/') {
        Some((hp, p)) => (hp, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    let (host, port_s) = host_port
        .split_once(':')
        .ok_or_else(|| format!("media loopback URL missing port: '{url}'"))?;
    if host != "127.0.0.1" {
        return Err(format!("media loopback URL must target 127.0.0.1 only (got '{host}')"));
    }
    let port: u16 = port_s
        .parse()
        .map_err(|_| format!("invalid port in media URL '{url}'"))?;
    Ok((host.to_string(), port, path))
}

/// Pure-Rust base64 decoder (`std` only, ignores ASCII whitespace).
pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let table = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let a = table(chunk[0]).ok_or("invalid base64 byte")?;
        let b = table(chunk[1]).ok_or("invalid base64 byte")?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = table(chunk[2]).ok_or("invalid base64 byte")?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = table(chunk[3]).ok_or("invalid base64 byte")?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Ok(out)
}

fn loopback_request(
    base_url: &str,
    method: &str,
    route: &str,
    json_body: Option<&str>,
) -> Result<(u16, String), String> {
    let (host, port, _) = parse_loopback_url(base_url)?;
    let addr = format!("{host}:{port}");
    let mut stream = TcpStream::connect(&addr)
        .map_err(|e| format!("failed connecting to sd-server at {addr}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let body = json_body.unwrap_or("");
    let req = if json_body.is_some() {
        format!(
            "{method} {route} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    } else {
        format!("{method} {route} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
    };
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("sd-server write failed: {e}"))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("sd-server read failed: {e}"))?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body_out) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response from sd-server".to_string())?;
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| "missing HTTP status code from sd-server".to_string())?;
    Ok((status, body_out.to_string()))
}

pub struct SdCppClient {
    pub base_url: String,
    pub allowed: bool,
}

impl SdCppClient {
    pub fn from_config(cfg: &BTreeMap<String, String>) -> Self {
        let base_url = cfg
            .get("media.sdcpp_url")
            .cloned()
            .unwrap_or_else(|| "http://127.0.0.1:1234".to_string());
        Self {
            base_url,
            allowed: diffusion_enabled(cfg),
        }
    }

    fn require_opt_in(&self) -> Result<(), String> {
        if !self.allowed {
            return Err("diffusion generation is disabled by default; set [media] enabled = true and allow_diffusion = true in config.toml".into());
        }
        Ok(())
    }

    pub fn generate_image(&self, prompt: &str, size: &str, out_path: &Path) -> Result<Value, String> {
        self.require_opt_in()?;
        let payload = obj([
            ("prompt", prompt.into()),
            ("size", size.into()),
            ("response_format", "b64_json".into()),
        ]);
        let (status, body) = loopback_request(
            &self.base_url,
            "POST",
            "/v1/images/generations",
            Some(&pjson::dumps(&payload)),
        )?;
        if !(200..300).contains(&status) {
            return Err(format!("sd-server returned HTTP {status}: {body}"));
        }
        let val = pjson::parse(&body).map_err(|e| format!("invalid sd-server JSON: {e}"))?;
        let b64 = val
            .get("data")
            .and_then(|d| match d {
                Value::Arr(items) => items.first(),
                _ => None,
            })
            .and_then(|it| it.get("b64_json"))
            .and_then(Value::as_str)
            .ok_or_else(|| "sd-server response missing data[0].b64_json".to_string())?;
        let bytes = base64_decode(b64)?;
        crate::write_atomic(out_path, &bytes)?;
        Ok(obj([
            ("path", crate::show(out_path).into()),
            ("bytes", (bytes.len() as i64).into()),
        ]))
    }

    pub fn submit_video_job(&self, payload: &Value) -> Result<Value, String> {
        self.require_opt_in()?;
        let (status, body) = loopback_request(
            &self.base_url,
            "POST",
            "/sdcpp/v1/vid_gen",
            Some(&pjson::dumps(payload)),
        )?;
        if !(200..300).contains(&status) {
            return Err(format!("sd-server vid_gen HTTP {status}: {body}"));
        }
        pjson::parse(&body).map_err(|e| format!("invalid vid_gen JSON: {e}"))
    }

    pub fn get_job(&self, job_id: &str) -> Result<Value, String> {
        self.require_opt_in()?;
        if job_id.trim().is_empty() || job_id.contains('/') || job_id.contains("..") {
            return Err(format!("invalid sdcpp job id '{job_id}'"));
        }
        let (status, body) = loopback_request(&self.base_url, "GET", &format!("/sdcpp/v1/jobs/{job_id}"), None)?;
        if !(200..300).contains(&status) {
            return Err(format!("sd-server job HTTP {status}: {body}"));
        }
        pjson::parse(&body).map_err(|e| format!("invalid job JSON: {e}"))
    }
}

/// Scaffold a minimal OpenVideoHarness-compatible project folder (`.ovh/project.json`, `assets/ledger.json`).
pub fn ovh_init_project(dir: &Path, title: &str, max_budget_usd: f64) -> Result<PathBuf, String> {
    fs::create_dir_all(dir.join(".ovh")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("assets")).map_err(|e| e.to_string())?;
    let project_json = obj([
        ("title", title.into()),
        ("format", Value::Int(1)),
        ("engine", "window.film".into()),
    ]);
    crate::write_atomic(&dir.join(".ovh").join("project.json"), pjson::dumps(&project_json).as_bytes())?;
    let ledger = obj([
        ("max_budget_usd", Value::Float(max_budget_usd.max(0.0))),
        ("spent_usd", Value::Float(0.0)),
        ("entries", Value::Arr(Vec::new())),
    ]);
    crate::write_atomic(&dir.join("assets").join("ledger.json"), pjson::dumps(&ledger).as_bytes())?;
    if !dir.join("BRIEF.md").exists() {
        crate::write_atomic(
            &dir.join("BRIEF.md"),
            format!("# {title}\n\n- Engine: deterministic `window.film` (`frame(t)`)\n").as_bytes(),
        )?;
    }
    Ok(dir.to_path_buf())
}

/// Enforce OpenVideoHarness budget ledger guard before any paid external asset step.
pub fn ovh_check_budget(project_dir: &Path, requested_usd: f64) -> Result<(), String> {
    let raw = fs::read_to_string(project_dir.join("assets").join("ledger.json"))
        .map_err(|e| format!("missing assets/ledger.json: {e}"))?;
    let val = pjson::parse(&raw)?;
    let max_b = val.get("max_budget_usd").and_then(Value::as_f64).unwrap_or(0.0);
    let spent = val.get("spent_usd").and_then(Value::as_f64).unwrap_or(0.0);
    if requested_usd < 0.0 || spent + requested_usd > max_b {
        return Err(format!(
            "OVH budget exceeded: spent ${spent:.2} + requested ${requested_usd:.2} > max ${max_b:.2}"
        ));
    }
    Ok(())
}

/// Serve a single static file request safely from `root` (loopback `window.film` helper, no traversal).
pub fn resolve_static_asset(root: &Path, url_path: &str) -> Result<PathBuf, String> {
    let clean = url_path.split('?').next().unwrap_or("/").trim_start_matches('/');
    let rel = if clean.is_empty() { Path::new("index.html") } else { Path::new(clean) };
    if rel.is_absolute() {
        return Err("absolute path rejected".into());
    }
    for comp in rel.components() {
        match comp {
            Component::CurDir | Component::Normal(_) => {}
            _ => return Err("path traversal rejected".into()),
        }
    }
    let joined = root.join(rel);
    let base_canon = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let target_canon = fs::canonicalize(&joined).map_err(|e| e.to_string())?;
    if !target_canon.starts_with(&base_canon) {
        return Err("static asset escapes project root".into());
    }
    Ok(target_canon)
}

/// Bind an ephemeral `127.0.0.1` listener for `window.film` static previews (returns listener + URL).
pub fn bind_window_film_host() -> Result<(TcpListener, String), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    Ok((listener, format!("http://127.0.0.1:{port}/")))
}

/// Pure-JSON `cinetic` script rehearsal validator (`edit.json` timings, overlap, reading speed WPM).
pub fn rehearse_edit_json(raw_json: &str) -> Result<Value, String> {
    let val = pjson::parse(raw_json).map_err(|e| format!("invalid edit.json: {e}"))?;
    let fps = val.get("fps").and_then(Value::as_f64).unwrap_or(30.0).max(1.0);
    let events = val
        .get("events")
        .and_then(|v| match v {
            Value::Arr(a) => Some(a),
            _ => None,
        })
        .ok_or_else(|| "edit.json missing 'events' array".to_string())?;

    let mut warnings = Vec::new();
    let mut max_frame = 0.0f64;
    for (idx, ev) in events.iter().enumerate() {
        let start_f = ev.get("frame").and_then(Value::as_f64).unwrap_or(0.0);
        let read_until = ev.get("read_until").and_then(Value::as_f64).unwrap_or(start_f + fps);
        let text = ev.get("line").and_then(Value::as_str).unwrap_or("");
        if read_until < start_f {
            warnings.push(format!("event[{idx}]: read_until ({read_until}) precedes frame ({start_f})"));
        }
        let dur_s = ((read_until - start_f) / fps).max(0.01);
        let words = text.split_whitespace().count();
        let wpm = (words as f64) / (dur_s / 60.0);
        if words > 0 && wpm > 220.0 {
            warnings.push(format!("event[{idx}]: reading speed {wpm:.0} WPM exceeds 220 WPM"));
        }
        if read_until > max_frame {
            max_frame = read_until;
        }
    }
    Ok(obj([
        ("fps", Value::Float(fps)),
        ("event_count", (events.len() as i64).into()),
        ("duration_s", Value::Float(max_frame / fps)),
        ("warnings", Value::Arr(warnings.into_iter().map(Value::Str).collect())),
    ]))
}

/// Offline `cinetic` audio catalog search & `CREDITS.md` emitter.
pub fn search_catalog_and_emit_credits(catalog_json: &str, query: &str) -> Result<(Vec<Value>, String), String> {
    let val = pjson::parse(catalog_json).map_err(|e| format!("invalid catalog.json: {e}"))?;
    let items = match val {
        Value::Arr(a) => a,
        Value::Obj(m) => m
            .get("tracks")
            .and_then(|v| match v {
                Value::Arr(a) => Some(a.clone()),
                _ => None,
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let q = query.trim().to_ascii_lowercase();
    let mut hits = Vec::new();
    let mut credits = vec!["# Audio Credits\n".to_string()];
    for item in items {
        let title = item.get("title").and_then(Value::as_str).unwrap_or("untitled");
        let license = item.get("license").and_then(Value::as_str).unwrap_or("unspecified");
        let tags = item.get("tags").and_then(Value::as_str).unwrap_or("");
        if !q.is_empty()
            && !title.to_ascii_lowercase().contains(&q)
            && !tags.to_ascii_lowercase().contains(&q)
        {
            continue;
        }
        let hash = crate::sha256::sha256_hex(title.as_bytes());
        credits.push(format!("- **{title}** — License: {license} (id-sha256: `{}`)", &hash[..12]));
        hits.push(item);
    }
    Ok((hits, credits.join("\n")))
}

/// Run `ffprobe` on a video file if installed on `PATH`.
pub fn ffprobe_qa(video_path: &Path) -> Result<Value, String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(video_path)
        .output()
        .map_err(|e| format!("ffprobe not available: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffprobe failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    pjson::parse(&String::from_utf8_lossy(&out.stdout))
        .map_err(|e| format!("invalid ffprobe JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn diffusion_disabled_by_default_omits_tools_and_refuses() {
        let empty = BTreeMap::new();
        assert!(!diffusion_enabled(&empty));
        let client = SdCppClient::from_config(&empty);
        let tmp = crate::test_scratch_dir("media_off");
        let err = client.generate_image("cat", "512x512", &tmp.join("x.png")).unwrap_err();
        assert!(err.contains("disabled by default"));

        let mut half = BTreeMap::new();
        half.insert("media.enabled".into(), "true".into());
        assert!(!diffusion_enabled(&half), "allow_diffusion must also be true");
    }

    #[test]
    fn sdcpp_loopback_mock_images_and_async_jobs_with_opt_in() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let resp_body = if req.starts_with("POST /v1/images/generations") {
                    r#"{"data":[{"b64_json":"aGVsbG8="}]}"#
                } else if req.starts_with("POST /sdcpp/v1/vid_gen") {
                    r#"{"job_id":"job-1","status":"queued"}"#
                } else {
                    r#"{"job_id":"job-1","status":"done"}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let mut cfg = BTreeMap::new();
        cfg.insert("media.enabled".into(), "true".into());
        cfg.insert("media.allow_diffusion".into(), "true".into());
        cfg.insert("media.sdcpp_url".into(), format!("http://127.0.0.1:{port}"));
        let client = SdCppClient::from_config(&cfg);
        let tmp = crate::test_scratch_dir("media_mock");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let out_img = tmp.join("out.bin");

        let img_res = client.generate_image("test", "256x256", &out_img).unwrap();
        assert_eq!(img_res.get("bytes").and_then(Value::as_int), Some(5));
        assert_eq!(fs::read(&out_img).unwrap(), b"hello");

        let job = client.submit_video_job(&obj([("prompt", "pan".into())])).unwrap();
        assert_eq!(job.get("job_id").and_then(Value::as_str), Some("job-1"));
        let status = client.get_job("job-1").unwrap();
        assert_eq!(status.get("status").and_then(Value::as_str), Some("done"));

        handle.join().unwrap();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ovh_ledger_budget_and_window_film_static_host() {
        let tmp = crate::test_scratch_dir("ovh_test");
        let _ = fs::remove_dir_all(&tmp);
        ovh_init_project(&tmp, "Demo Film", 5.0).unwrap();
        ovh_check_budget(&tmp, 2.5).unwrap();
        assert!(ovh_check_budget(&tmp, 10.0).unwrap_err().contains("budget exceeded"));

        fs::write(tmp.join("index.html"), "<html></html>").unwrap();
        let ok = resolve_static_asset(&tmp, "/index.html").unwrap();
        assert!(ok.ends_with("index.html"));
        assert!(resolve_static_asset(&tmp, "/../secret.txt").is_err());

        let (listener, url) = bind_window_film_host().unwrap();
        assert!(url.starts_with("http://127.0.0.1:"));
        drop(listener);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cinetic_edit_json_rehearsal_and_catalog_credits() {
        let edit = r#"{"fps":30,"events":[{"frame":0,"read_until":30,"line":"One two three four five six seven eight"}]}"#;
        let rep = rehearse_edit_json(edit).unwrap();
        assert_eq!(rep.get("event_count").and_then(Value::as_int), Some(1));
        let warn_cnt = match rep.get("warnings") {
            Some(Value::Arr(a)) => a.len(),
            _ => 0,
        };
        assert_eq!(warn_cnt, 1, "should warn when reading speed > 220 WPM");

        let cat = r#"{"tracks":[{"title":"Pulse Bed","tags":"ambient synth","license":"CC0"},{"title":"Kick Hit","tags":"sfx","license":"CC-BY"}]}"#;
        let (hits, credits) = search_catalog_and_emit_credits(cat, "ambient").unwrap();
        assert_eq!(hits.len(), 1);
        assert!(credits.contains("Pulse Bed"));
        assert!(credits.contains("CC0"));
        assert!(!credits.contains("Kick Hit"));
    }
}
