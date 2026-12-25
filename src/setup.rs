//! Adds the filter to the user's PipeWire, and takes it out again. Never needs root.
use crate::settings::{Settings, config_dir, filter_path, write_atomic};
use std::{fs, path::PathBuf, process::Command};

const PLUGINS: [(&str, &str); 3] = [
    ("libdeep_filter_ladspa.so", "DeepFilterNet LADSPA plugin"),
    ("sc4m_1916.so", "swh-plugins"),
    ("fast_lookahead_limiter_1913.so", "swh-plugins"),
];
const SYSTEM_DIRS: [&str; 5] = ["/usr/lib/ladspa", "/usr/lib64/ladspa", "/usr/local/lib/ladspa", "/usr/lib/x86_64-linux-gnu/ladspa", "/usr/lib/aarch64-linux-gnu/ladspa"];

fn drop_in() -> PathBuf { config_dir().join("systemd/user/filter-chain.service.d/video-mic.conf") }

fn plugin_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/lib/video-mic"));
    home.into_iter().chain(SYSTEM_DIRS.map(PathBuf::from)).collect()
}

fn missing() -> Vec<&'static str> {
    let dirs = plugin_dirs();
    let mut m: Vec<_> = PLUGINS.iter().filter(|(f, _)| !dirs.iter().any(|d| d.join(f).exists())).map(|p| p.1).collect();
    m.dedup();
    m
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let o = Command::new("systemctl").arg("--user").args(args).output().map_err(|e| format!("Can't run systemctl: {e}"))?;
    if o.status.success() { Ok(()) } else { Err(format!("systemctl {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim())) }
}

pub fn install(s: &Settings) -> Result<(), String> {
    let m = missing();
    if !m.is_empty() { return Err(format!("Missing audio plugins: {}. See the install steps in the README.", m.join(", "))) }
    s.save().map_err(|e| format!("Can't save settings: {e}"))?;
    let unit = format!("[Service]\nEnvironment=LADSPA_PATH=%h/.local/lib/video-mic:{}\n", SYSTEM_DIRS.join(":"));
    write_atomic(drop_in(), &unit).map_err(|e| format!("Can't write {}: {e}", drop_in().display()))?;
    systemctl(&["daemon-reload"])?;
    // Not "enable": the unit also names pipewire.socket, and undoing that later could turn off PipeWire itself.
    systemctl(&["add-wants", "default.target", "filter-chain.service"])?;
    systemctl(&["restart", "filter-chain.service"])
}

pub fn remove() -> Result<(), String> {
    // Other filters may be using the same service; only stop it when ours is the last one.
    let others = fs::read_dir(filter_path().parent().unwrap()).is_ok_and(|d| d.flatten().any(|f| f.path() != filter_path()));
    let mut files = vec![filter_path(), drop_in()];
    if !others { files.push(config_dir().join("systemd/user/default.target.wants/filter-chain.service")); }
    for p in files {
        match fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("Can't remove {}: {e}", p.display())),
            _ => {}
        }
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&[if others { "restart" } else { "stop" }, "filter-chain.service"])
}
