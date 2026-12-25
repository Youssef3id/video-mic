mod audio;
mod settings;
mod setup;
mod ui;

use settings::{Settings, builtin_presets, same};

const HELP: &str = "video-mic                 open the window
video-mic on|off|toggle   turn the voice sound on or off
video-mic preset NAME     use a preset, e.g. \"Studio\"
video-mic status          show what is active
video-mic remove          stop the filter and remove its PipeWire files
video-mic --version";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = if args.is_empty() { ui::open() } else { command(&args) };
    if let Err(e) = result { eprintln!("{e}"); std::process::exit(1); }
}

fn command(args: &[String]) -> Result<(), String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if matches!(words[..], ["help" | "-h" | "--help"]) { println!("{HELP}"); return Ok(()) }
    if matches!(words[..], ["--version" | "-V"]) { println!("video-mic {}", env!("CARGO_PKG_VERSION")); return Ok(()) }
    if matches!(words[..], ["remove"]) { setup::remove()?; println!("Removed. Your saved presets were kept."); return Ok(()) }
    if !matches!(words[..], ["on" | "off" | "toggle" | "status"] | ["preset", _]) { return Err(HELP.into()) }
    let mut s = Settings::load()?.unwrap_or_default();
    let mut state = audio::read_state()?;
    if state.filter.is_none() && !matches!(words[..], ["status"]) {
        setup::install(&s)?;
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            state = audio::read_state()?;
            if state.filter.is_some() { break }
        }
    }
    let filter = state.filter.clone();
    if let Some(f) = &filter { s.enabled = f.enabled; s.values = f.values; }
    match words[..] {
        ["on"] => s.enabled = true,
        ["off"] => s.enabled = false,
        ["toggle"] => s.enabled = !s.enabled,
        ["preset", name] => {
            let all = builtin_presets().into_iter().chain(s.presets.clone());
            s.values = all.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).ok_or(format!("No preset called \"{name}\""))?.1;
        }
        ["status"] => {}
        _ => return Err(HELP.into()),
    }
    let f = filter.ok_or("The mic filter is not running. Start it with: video-mic on")?;
    if words[0] != "status" {
        audio::set_values(&f, &s.values)?;
        audio::set_enabled(&f, s.enabled)?;
        s.save().map_err(|e| format!("Can't save settings: {e}"))?;
    }
    let preset = builtin_presets().into_iter().chain(s.presets.clone()).find(|(_, v)| same(v, &s.values)).map_or("custom".into(), |p| p.0);
    println!("{} | preset: {preset} | mic: {}", if s.enabled { "on" } else { "off" }, state.mic().map_or("none", |m| &m.label));
    Ok(())
}
