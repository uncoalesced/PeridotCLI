// Engineered by uncoalesced
//! `peridot wire` subcommand: status, search, feed, read, cite.

use std::path::Path;

pub fn wire_cmd(argv: &[String], _cwd: &Path) -> Result<String, String> {
    let cfg = crate::load_config();
    let sub = argv.first().map(String::as_str).unwrap_or("status");
    let enabled = tools::wire::wire_enabled(&cfg);
    let allow_private = cfg
        .get("wire.allow_private")
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    match sub {
        "status" => {
            let mode = tools::wire::wire_mode(&cfg);
            Ok(format!(
                "wire enabled: {enabled}\nwire mode: {mode}\nallow_private: {allow_private}\n(enable via `peridot onboarding` or `[wire] enabled = true` in config.toml; automatically disabled when `[cloud] enabled = false`)"
            ))
        }
        "search" => {
            if !enabled {
                return Err("wire is disabled (enable in `peridot onboarding` or set [wire] enabled = true with cloud enabled)".into());
            }
            let query = argv.get(1).ok_or("usage: peridot wire search <query>")?;
            let hits = tools::wire::wire_search(query, 8, allow_private)?;
            let arr: Vec<pjson::Value> = hits
                .into_iter()
                .map(|h| {
                    pjson::obj([
                        ("url", h.url.into()),
                        ("title", h.title.into()),
                        ("source", h.source.into()),
                        ("snippet", h.snippet.into()),
                        ("score", pjson::Value::Float(h.score)),
                    ])
                })
                .collect();
            Ok(pjson::dumps(&pjson::Value::Arr(arr)))
        }
        "read" => {
            if !enabled {
                return Err("wire is disabled (enable in `peridot onboarding` or set [wire] enabled = true with cloud enabled)".into());
            }
            let url = argv.get(1).ok_or("usage: peridot wire read <url> [query]")?;
            let q = argv.get(2).map(String::as_str);
            let max_tok = crate::hardware::load_cached_hardware()
                .map(|h| match h.tier {
                    crate::hardware::HardwareTier::Edge => 800,
                    crate::hardware::HardwareTier::Consumer => 1600,
                    _ => 3000,
                })
                .unwrap_or(1600);
            tools::wire::wire_read_url(url, q, max_tok, allow_private)
        }
        "feed" => {
            if !enabled {
                return Err("wire is disabled (enable in `peridot onboarding` or set [wire] enabled = true with cloud enabled)".into());
            }
            let platform = argv.get(1).ok_or("usage: peridot wire feed <reddit|hn|github|arxiv|rss> <target> [limit]")?;
            let target = argv.get(2).map(String::as_str).unwrap_or("");
            let limit = argv
                .get(3)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(8)
                .clamp(1, 30);
            let hits = tools::wire::wire_feed(platform, target, limit, allow_private)?;
            let arr: Vec<pjson::Value> = hits
                .into_iter()
                .map(|h| {
                    pjson::obj([
                        ("url", h.url.into()),
                        ("title", h.title.into()),
                        ("source", h.source.into()),
                        ("snippet", h.snippet.into()),
                        ("score", pjson::Value::Float(h.score)),
                    ])
                })
                .collect();
            Ok(pjson::dumps(&pjson::Value::Arr(arr)))
        }
        "cite" => {
            if !enabled {
                return Err("wire is disabled".into());
            }
            let text = argv.get(1).ok_or("usage: peridot wire cite <text>")?;
            Ok(pjson::dumps(&tools::wire::wire_cite_text(text, allow_private)))
        }
        other => Err(format!("unknown wire subcommand '{other}' (use: status, search, feed, read, cite)")),
    }
}
