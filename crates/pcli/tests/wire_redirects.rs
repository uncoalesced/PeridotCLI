// Engineered by uncoalesced
//! The wire SSRF guard must hold on every redirect hop, not only on the first URL.
//! A fake HTTP proxy stands in for the internet: real curl runs offline and every request is recorded.
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

const PRIVATE_BODY: &str = "INTERNAL-ONLY-DATA";

/// Hosts under `public.test` redirect by path; any other host answers with `PRIVATE_BODY`.
fn fake_internet() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let line = String::from_utf8_lossy(&req).lines().next().unwrap_or("").to_string();
            let url = line.split(' ').nth(1).unwrap_or("").to_string();
            log.lock().unwrap().push(url.clone());
            let redirect = match url.strip_prefix("http://public.test") {
                Some("/metadata") => Some("http://169.254.169.254/latest/meta-data/"),
                Some("/loopback") => Some("http://127.0.0.1:8080/"),
                Some("/no-slash") => Some("http://127.0.0.1?x"),
                Some("/glob") => Some("http://{127.0.0.1}/"),
                Some("/fullwidth") => Some("http://%EF%BC%91%EF%BC%92%EF%BC%97.0.0.1/"),
                Some("/second-hop") => Some("/loopback"),
                Some("/profile") => Some("http://public.test/settings/keys"),
                Some("/scheme") => Some("ftp://public.test/file"),
                Some("/loop") => Some("/loop"),
                Some("/relative") => Some("caf\u{e9}?q=1"),
                _ => None,
            };
            let reply = match redirect {
                Some(to) => format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                None => {
                    let body = if url.starts_with("http://public.test/caf") { "public page" } else { PRIVATE_BODY };
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                }
            };
            let _ = s.write_all(reply.as_bytes());
        }
    });
    (port, seen)
}

fn wire_read(home: &Path, port: u16, url: &str) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_peridot"))
        .args(["wire", "read", url])
        .env("PERIDOT_HOME", home)
        .env_remove("PERIDOT_CLI_CONFIG")
        .env_remove("ALL_PROXY")
        .env_remove("all_proxy")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .env("http_proxy", format!("http://127.0.0.1:{port}"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

#[test]
fn wire_read_checks_every_redirect_hop() {
    let home = tools::test_scratch_dir("wire_redirects");
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("config.toml"), "[wire]\nenabled = true\n").unwrap();
    let (port, seen) = fake_internet();

    let mut leaks = Vec::new();
    for url in [
        "http://public.test/metadata",
        "http://public.test/loopback",
        "http://public.test/no-slash",
        "http://public.test/glob",
        "http://public.test/fullwidth",
        "http://public.test/second-hop",
        "http://public.test/profile",
        "http://public.test/scheme",
        "http://127.0.0.1?x",
        "http://127.0.0.1#x",
        "http://{127.0.0.1}/",
        "http://12[7-7].0.0.1/",
        "http://%EF%BC%91%EF%BC%92%EF%BC%97.0.0.1/",
        "http://127%E3%80%820.0.1/",
    ] {
        seen.lock().unwrap().clear();
        let (ok, text) = wire_read(&home, port, url);
        let requests = seen.lock().unwrap().clone();
        let escaped = requests.iter().any(|r| !r.starts_with("http://public.test/") || r.contains("/settings"));
        if ok || escaped || text.contains(PRIVATE_BODY) {
            leaks.push(format!("{url}: ok={ok} requests={requests:?}"));
        }
    }
    assert!(leaks.is_empty(), "blocked targets were reached:\n{}", leaks.join("\n"));

    // An ordinary relative redirect still works, non-ASCII path included.
    let (ok, text) = wire_read(&home, port, "http://public.test/relative");
    assert!(ok && text.contains("public page"), "{text}");

    // A redirect loop ends with an error instead of running until the timeout.
    seen.lock().unwrap().clear();
    let (ok, text) = wire_read(&home, port, "http://public.test/loop");
    assert!(!ok && text.contains("too many redirects"), "{text}");
    assert_eq!(seen.lock().unwrap().len(), 9);
    let _ = fs::remove_dir_all(&home);
}
