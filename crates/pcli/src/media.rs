// Engineered by uncoalesced
//! `peridot media` subcommand: doctor, models, image, video, ovh-init, ovh-check, ovh-serve, rehearsal, credits, qa.

use pjson::{obj, Value};
use std::fs;
use std::path::{Path, PathBuf};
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

fn flag_val(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
}

pub fn media_cmd(argv: &[String], cwd: &Path) -> Result<String, String> {
    let cfg = crate::load_config();
    let sub = argv.first().map(String::as_str).unwrap_or("doctor");
    match sub {
        "doctor" => {
            let diff_on = tools::media::diffusion_enabled(&cfg);
            let bins = ["ffmpeg", "ffprobe", "node", "python", "blender", "chrome", "ovh", "sd-cli", "sd-server"];
            let mut lines = vec![format!("media diffusion enabled: {diff_on} (default ON; opt out via [media] allow_diffusion = false)")];
            for b in bins {
                lines.push(format!("  {:<10} {}", b, if probe_bin(b) { "found" } else { "not found" }));
            }
            Ok(lines.join("\n"))
        }
        "models" => {
            let client = tools::media::SdCppClient::from_config(&cfg);
            let status = client.models_status().unwrap_or(Value::Null);
            let recipes = client.list_recipes().unwrap_or(Value::Null);
            let files = client.list_model_files().unwrap_or(Value::Null);
            Ok(pjson::dumps(&obj([
                ("status", status),
                ("recipes", recipes),
                ("files", files),
            ])))
        }
        "image" => {
            let prompt = argv.get(1).ok_or("usage: peridot media image <prompt> [--size WxH] [--out file.png]")?;
            let size = flag_val(&argv[2..], "--size").unwrap_or_else(|| "512x512".into());
            let out_rel = flag_val(&argv[2..], "--out").unwrap_or_else(|| "output.png".into());
            let out_path = cwd.join(out_rel);
            let client = tools::media::SdCppClient::from_config(&cfg);
            let val = client.generate_image(prompt, &size, &out_path)?;
            Ok(pjson::dumps(&val))
        }
        "video" => {
            let prompt = argv.get(1).ok_or("usage: peridot media video <prompt> [--frames N] [--fps N]")?;
            let frames = flag_val(&argv[2..], "--frames")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(33);
            let fps = flag_val(&argv[2..], "--fps")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(16);
            let client = tools::media::SdCppClient::from_config(&cfg);
            let payload = obj([
                ("prompt", prompt.as_str().into()),
                ("video_frames", Value::Int(frames)),
                ("fps", Value::Int(fps)),
            ]);
            let val = client.submit_video_job(&payload)?;
            Ok(pjson::dumps(&val))
        }
        "ovh-init" => {
            let dir = argv.get(1).map(|s| cwd.join(s)).unwrap_or_else(|| cwd.to_path_buf());
            let title = argv.get(2).map(String::as_str).unwrap_or("Untitled Film");
            let path = tools::media::ovh_init_project(&dir, title, 0.0)?;
            Ok(format!("initialized OVH project at {}", tools::show(&path)))
        }
        "ovh-check" => {
            let file = argv.get(1).ok_or("usage: peridot media ovh-check <video>")?;
            let ovh_dir = cfg.get("media.ovh_dir").map(PathBuf::from);
            let val = tools::media::ovh_check_video(&cwd.join(file), ovh_dir.as_deref())?;
            Ok(pjson::dumps(&val))
        }
        "ovh-serve" => {
            let dir = argv.get(1).map(|s| cwd.join(s)).unwrap_or_else(|| cwd.to_path_buf());
            let (listener, url) = tools::media::bind_window_film_host()?;
            eprintln!("Serving window.film preview at {url} (Ctrl+C to stop)");
            tools::media::serve_window_film_loop(&listener, &dir, None)?;
            Ok(format!("stopped preview server at {url}"))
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
        other => Err(format!(
            "unknown media subcommand '{other}' (use: doctor, models, image, video, ovh-init, ovh-check, ovh-serve, rehearsal, credits, qa)"
        )),
    }
}
