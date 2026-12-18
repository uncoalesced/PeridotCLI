// Engineered by uncoalesced
//! `peridot media` subcommand: tool probing (`doctor`), `cinetic` rehearsal/credits, `ovh-init`, and `ffprobe` QA.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

fn probe_bin(name: &str) -> bool {
    Command::new(name)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn media_cmd(argv: &[String], cwd: &Path) -> Result<String, String> {
    let cfg = crate::load_config();
    let sub = argv.first().map(String::as_str).unwrap_or("doctor");
    match sub {
        "doctor" => {
            let diff_on = tools::media::diffusion_enabled(&cfg);
            let bins = ["ffmpeg", "ffprobe", "node", "python", "blender", "chrome", "ovh", "sd-cli", "sd-server"];
            let mut lines = vec![format!("media diffusion opt-in: {diff_on}")];
            for b in bins {
                lines.push(format!("  {:<10} {}", b, if probe_bin(b) { "found" } else { "not found" }));
            }
            Ok(lines.join("\n"))
        }
        "ovh-init" => {
            let dir = argv.get(1).map(|s| cwd.join(s)).unwrap_or_else(|| cwd.to_path_buf());
            let title = argv.get(2).map(String::as_str).unwrap_or("Untitled Film");
            let path = tools::media::ovh_init_project(&dir, title, 0.0)?;
            Ok(format!("initialized OVH project at {}", tools::show(&path)))
        }
        "rehearsal" => {
            let file = argv.get(1).ok_or("usage: peridot media rehearsal <edit.json>")?;
            let raw = fs::read_to_string(cwd.join(file)).map_err(|e| format!("{file}: {e}"))?;
            let rep = tools::media::rehearse_edit_json(&raw)?;
            Ok(pjson::dumps(&rep))
        }
        "credits" => {
            let file = argv.get(1).ok_or("usage: peridot media credits <catalog.json> [query]")?;
            let q = argv.get(2).map(String::as_str).unwrap_or("");
            let raw = fs::read_to_string(cwd.join(file)).map_err(|e| format!("{file}: {e}"))?;
            let (_, md) = tools::media::search_catalog_and_emit_credits(&raw, q)?;
            Ok(md)
        }
        "qa" => {
            let file = argv.get(1).ok_or("usage: peridot media qa <video>")?;
            let val = tools::media::ffprobe_qa(&cwd.join(file))?;
            Ok(pjson::dumps(&val))
        }
        other => Err(format!("unknown media subcommand '{other}' (use: doctor, ovh-init, rehearsal, credits, qa)")),
    }
}
