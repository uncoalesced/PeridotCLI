// Engineered by uncoalesced
//! Zero-dependency cross-platform hardware profiler spanning 2 GB edge devices up to 1 TB+ VRAM / unified-memory clusters.
//! Persists `~/.prdt/hardware.json` and emits a compact <= 350-byte prompt capability envelope for both local and cloud models.

use pjson::{obj, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareTier {
    /// <= 4 GB VRAM / Termux / CPU-only edge devices (0.5B-3B quantized GGUFs).
    Edge,
    /// 5-16 GB VRAM consumer GPUs (4B-14B dense or compact MoE).
    Consumer,
    /// 17-96 GB VRAM / unified memory workstations (32B-120B, parallel local slots, co-resident diffusion).
    Workstation,
    /// 97 GB-1 TB+ VRAM / unified memory / multi-GPU clusters (235B-671B+, parallel multi-instance Qwen 4 pools).
    ClusterUltra,
}

impl HardwareTier {
    pub fn as_str(self) -> &'static str {
        match self {
            HardwareTier::Edge => "edge",
            HardwareTier::Consumer => "consumer",
            HardwareTier::Workstation => "workstation",
            HardwareTier::ClusterUltra => "cluster_ultra",
        }
    }

    pub fn from_usable_vram_gb(usable_gb: u64) -> Self {
        match usable_gb {
            0..=4 => HardwareTier::Edge,
            5..=16 => HardwareTier::Consumer,
            17..=96 => HardwareTier::Workstation,
            _ => HardwareTier::ClusterUltra,
        }
    }

    pub fn to_prompt_tier(self) -> agent::prompts::HardwareTier {
        match self {
            HardwareTier::Edge => agent::prompts::HardwareTier::Edge,
            HardwareTier::Consumer => agent::prompts::HardwareTier::Consumer,
            HardwareTier::Workstation => agent::prompts::HardwareTier::Workstation,
            HardwareTier::ClusterUltra => agent::prompts::HardwareTier::ClusterUltra,
        }
    }

    pub fn recommended_slots(self, gpu_count: usize, usable_vram_gb: u64) -> usize {
        let gpus = gpu_count.max(1);
        match self {
            HardwareTier::Edge => 1,
            HardwareTier::Consumer => {
                if usable_vram_gb >= 12 { 2 } else { 1 }
            }
            HardwareTier::Workstation => {
                (gpus * 2).max(2).min(6)
            }
            HardwareTier::ClusterUltra => {
                if usable_vram_gb >= 512 {
                    (gpus * 4).max(8).min(32)
                } else {
                    (gpus * 2).max(4).min(16)
                }
            }
        }
    }

    pub fn recommended_ctx(self) -> u32 {
        match self {
            HardwareTier::Edge => 4096,
            HardwareTier::Consumer => 16384,
            HardwareTier::Workstation => 65536,
            HardwareTier::ClusterUltra => 131072,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub name: String,
    pub vram_gb: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareProfile {
    pub os: String,
    pub arch: String,
    pub cpu_cores: usize,
    pub total_ram_gb: u64,
    pub unified_memory: bool,
    pub gpus: Vec<GpuInfo>,
    pub total_vram_gb: u64,
    pub usable_vram_gb: u64,
    pub tier: HardwareTier,
    pub recommended_local_slots: usize,
    pub recommended_ctx: u32,
    pub detected_backends: Vec<String>,
}

impl HardwareProfile {
    pub fn from_parts(
        os: impl Into<String>,
        arch: impl Into<String>,
        cpu_cores: usize,
        total_ram_gb: u64,
        unified_memory: bool,
        gpus: Vec<GpuInfo>,
        detected_backends: Vec<String>,
    ) -> Self {
        let total_vram_gb: u64 = if unified_memory {
            total_ram_gb
        } else {
            gpus.iter().map(|g| g.vram_gb).sum()
        };
        let usable_vram_gb = if unified_memory {
            (total_ram_gb * 3) / 4
        } else if total_vram_gb > 0 {
            total_vram_gb
        } else {
            (total_ram_gb / 2).max(1)
        };
        let tier = HardwareTier::from_usable_vram_gb(usable_vram_gb);
        let recommended_local_slots = tier.recommended_slots(gpus.len(), usable_vram_gb);
        let recommended_ctx = tier.recommended_ctx();
        Self {
            os: os.into(),
            arch: arch.into(),
            cpu_cores: cpu_cores.max(1),
            total_ram_gb,
            unified_memory,
            gpus,
            total_vram_gb,
            usable_vram_gb,
            tier,
            recommended_local_slots,
            recommended_ctx,
            detected_backends,
        }
    }

    pub fn to_json(&self) -> Value {
        let gpus_arr: Vec<Value> = self
            .gpus
            .iter()
            .map(|g| obj([("name", g.name.as_str().into()), ("vram_gb", Value::Int(g.vram_gb as i64))]))
            .collect();
        let backends_arr: Vec<Value> = self.detected_backends.iter().map(|b| Value::Str(b.clone())).collect();
        obj([
            ("os", self.os.as_str().into()),
            ("arch", self.arch.as_str().into()),
            ("cpu_cores", Value::Int(self.cpu_cores as i64)),
            ("total_ram_gb", Value::Int(self.total_ram_gb as i64)),
            ("unified_memory", self.unified_memory.into()),
            ("gpus", Value::Arr(gpus_arr)),
            ("total_vram_gb", Value::Int(self.total_vram_gb as i64)),
            ("usable_vram_gb", Value::Int(self.usable_vram_gb as i64)),
            ("tier", self.tier.as_str().into()),
            ("recommended_local_slots", Value::Int(self.recommended_local_slots as i64)),
            ("recommended_ctx", Value::Int(self.recommended_ctx as i64)),
            ("detected_backends", Value::Arr(backends_arr)),
        ])
    }

    pub fn from_json(val: &Value) -> Option<Self> {
        let os = val.get("os").and_then(Value::as_str)?.to_string();
        let arch = val.get("arch").and_then(Value::as_str).unwrap_or("unknown").to_string();
        let cpu_cores = val.get("cpu_cores").and_then(Value::as_int).unwrap_or(1).max(1) as usize;
        let total_ram_gb = val.get("total_ram_gb").and_then(Value::as_int).unwrap_or(0).max(0) as u64;
        let unified_memory = val.get("unified_memory").map(Value::truthy).unwrap_or(false);
        let gpus: Vec<GpuInfo> = val
            .get("gpus")
            .and_then(Value::as_arr)
            .map(|arr| {
                arr.iter()
                    .filter_map(|g| {
                        Some(GpuInfo {
                            name: g.get("name").and_then(Value::as_str)?.to_string(),
                            vram_gb: g.get("vram_gb").and_then(Value::as_int).unwrap_or(0).max(0) as u64,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let detected_backends: Vec<String> = val
            .get("detected_backends")
            .and_then(Value::as_arr)
            .map(|arr| arr.iter().filter_map(|b| b.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        Some(Self::from_parts(os, arch, cpu_cores, total_ram_gb, unified_memory, gpus, detected_backends))
    }
}

pub fn hardware_profile_path() -> PathBuf {
    crate::home::prdt_home().join("hardware.json")
}

fn run_capture(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        None
    }
}

fn probe_nvidia_smi() -> Vec<GpuInfo> {
    let Some(raw) = run_capture("nvidia-smi", &["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"]) else {
        return Vec::new();
    };
    let mut gpus = Vec::new();
    for line in raw.lines() {
        let Some((name, mem)) = line.rsplit_once(',') else { continue };
        if let Ok(mb) = mem.trim().parse::<u64>() {
            gpus.push(GpuInfo {
                name: name.trim().to_string(),
                vram_gb: (mb + 512) / 1024,
            });
        }
    }
    gpus
}

fn detect_backends() -> Vec<String> {
    let mut found = Vec::new();
    for bin in ["llama-server", "strata-poly", "sd-server", "sd-cli", "ollama", "ffmpeg", "ffprobe"] {
        let ok = Command::new(bin)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            found.push(bin.to_string());
        }
    }
    found
}

/// Probe host hardware (CPU, RAM, multi-GPU VRAM / Apple Silicon unified memory, local backends).
pub fn detect_hardware() -> HardwareProfile {
    let cpu_cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let mut gpus = probe_nvidia_smi();
    let mut total_ram_gb = 0u64;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut unified_memory = false;

    #[cfg(target_os = "macos")]
    {
        if let Some(mem) = run_capture("sysctl", &["-n", "hw.memsize"]) {
            if let Ok(bytes) = mem.trim().parse::<u64>() {
                total_ram_gb = bytes / (1024 * 1024 * 1024);
            }
        }
        if let Some(brand) = run_capture("sysctl", &["-n", "machdep.cpu.brand_string"]) {
            let b = brand.trim();
            if b.contains("Apple") {
                unified_memory = true;
                if gpus.is_empty() {
                    gpus.push(GpuInfo {
                        name: b.to_string(),
                        vram_gb: (total_ram_gb * 3) / 4,
                    });
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(ram_s) = run_capture(
            "powershell",
            &["-NoProfile", "-Command", "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory"],
        ) {
            if let Ok(bytes) = ram_s.trim().parse::<u64>() {
                total_ram_gb = (bytes + (512 * 1024 * 1024)) / (1024 * 1024 * 1024);
            }
        }
        if gpus.is_empty() {
            if let Some(vc) = run_capture(
                "powershell",
                &[
                    "-NoProfile",
                    "-Command",
                    "Get-CimInstance Win32_VideoController | ForEach-Object { \"$($_.Name)|$($_.AdapterRAM)\" }",
                ],
            ) {
                for line in vc.lines() {
                    if let Some((name, bytes_s)) = line.split_once('|') {
                        let bytes = bytes_s.trim().parse::<u64>().unwrap_or(0);
                        if !name.trim().is_empty() {
                            gpus.push(GpuInfo {
                                name: name.trim().to_string(),
                                vram_gb: bytes / (1024 * 1024 * 1024),
                            });
                        }
                    }
                }
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    if let Some(kb_s) = rest.split_whitespace().next() {
                        if let Ok(kb) = kb_s.parse::<u64>() {
                            total_ram_gb = (kb + 524_288) / (1024 * 1024);
                        }
                    }
                    break;
                }
            }
        }
        if gpus.is_empty() {
            if let Ok(rd) = fs::read_dir("/sys/class/drm") {
                for entry in rd.flatten() {
                    let vram_file = entry.path().join("device").join("mem_info_vram_total");
                    if let Ok(s) = fs::read_to_string(&vram_file) {
                        if let Ok(bytes) = s.trim().parse::<u64>() {
                            if bytes > 0 {
                                gpus.push(GpuInfo {
                                    name: entry.file_name().to_string_lossy().into_owned(),
                                    vram_gb: bytes / (1024 * 1024 * 1024),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    HardwareProfile::from_parts(
        std::env::consts::OS,
        std::env::consts::ARCH,
        cpu_cores,
        total_ram_gb,
        unified_memory,
        gpus,
        detect_backends(),
    )
}

pub fn save_hardware_profile(profile: &HardwareProfile) -> Result<PathBuf, String> {
    let p = hardware_profile_path();
    save_hardware_profile_to(&p, profile)?;
    Ok(p)
}

pub fn save_hardware_profile_to(path: &Path, profile: &HardwareProfile) -> Result<(), String> {
    tools::write_atomic(path, pjson::dumps(&profile.to_json()).as_bytes())
}

pub fn load_cached_hardware() -> Option<HardwareProfile> {
    let raw = fs::read_to_string(hardware_profile_path()).ok()?;
    let val = pjson::parse(&raw).ok()?;
    HardwareProfile::from_json(&val)
}

/// Compact <= 350-byte hardware envelope injected into both local and cloud system prompts (0 ms I/O when cached).
pub fn format_prompt_envelope(hw: &HardwareProfile) -> String {
    let gpu_summary = if hw.gpus.is_empty() {
        "CPU-only".to_string()
    } else if hw.gpus.len() == 1 {
        format!("{} ({}GB)", hw.gpus[0].name, hw.gpus[0].vram_gb)
    } else {
        format!("{}x GPU ({}GB total)", hw.gpus.len(), hw.total_vram_gb)
    };
    let mem_kind = if hw.unified_memory { "unified" } else { "VRAM" };
    let backends = if hw.detected_backends.is_empty() {
        "none".to_string()
    } else {
        hw.detected_backends.join(",")
    };
    let s = format!(
        "# Local Hardware Envelope\nOS: {}/{} | CPU: {}c | RAM: {}GB | GPU: {} | Usable {mem_kind}: {}GB | Tier: {} | Max local slots: {} | Rec ctx: {} | Backends: {}",
        hw.os,
        hw.arch,
        hw.cpu_cores,
        hw.total_ram_gb,
        gpu_summary,
        hw.usable_vram_gb,
        hw.tier.as_str(),
        hw.recommended_local_slots,
        hw.recommended_ctx,
        backends
    );
    if s.len() <= 350 {
        s
    } else {
        s.chars().take(347).collect::<String>() + "..."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_tiers_span_2gb_edge_to_1tb_cluster_ultra() {
        let edge = HardwareProfile::from_parts("android", "aarch64", 8, 4, false, vec![GpuInfo { name: "Adreno".into(), vram_gb: 2 }], vec![]);
        assert_eq!(edge.tier, HardwareTier::Edge);
        assert_eq!(edge.recommended_local_slots, 1);
        assert_eq!(edge.recommended_ctx, 4096);

        let cons = HardwareProfile::from_parts("windows", "x86_64", 16, 32, false, vec![GpuInfo { name: "RTX 4060".into(), vram_gb: 8 }], vec!["llama-server".into()]);
        assert_eq!(cons.tier, HardwareTier::Consumer);
        assert_eq!(cons.recommended_local_slots, 1);

        let ws = HardwareProfile::from_parts("macos", "aarch64", 16, 64, true, vec![GpuInfo { name: "Apple M4 Max".into(), vram_gb: 48 }], vec![]);
        assert_eq!(ws.tier, HardwareTier::Workstation);
        assert_eq!(ws.usable_vram_gb, 48);
        assert!(ws.recommended_local_slots >= 2);

        let m_ultra = HardwareProfile::from_parts("macos", "aarch64", 32, 192, true, vec![GpuInfo { name: "Apple M3 Ultra".into(), vram_gb: 144 }], vec![]);
        assert_eq!(m_ultra.tier, HardwareTier::ClusterUltra);

        let tb = HardwareProfile::from_parts(
            "linux",
            "x86_64",
            128,
            2048,
            false,
            (0..8).map(|i| GpuInfo { name: format!("H200-{i}"), vram_gb: 128 }).collect(),
            vec!["llama-server".into(), "sd-server".into()],
        );
        assert_eq!(tb.total_vram_gb, 1024);
        assert_eq!(tb.tier, HardwareTier::ClusterUltra);
        assert!(tb.recommended_local_slots >= 16);

        for p in [&edge, &cons, &ws, &m_ultra, &tb] {
            let env = format_prompt_envelope(p);
            assert!(env.len() <= 350, "envelope too big: {} bytes", env.len());
            let rt = HardwareProfile::from_json(&p.to_json()).unwrap();
            assert_eq!(rt.tier, p.tier);
        }
    }
}
