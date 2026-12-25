//! Talks to PipeWire through its command line tools.
use crate::settings::{PARAMS, Settings, Values};
use serde_json::Value;
use std::{
    io::Read,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const RATE: usize = 48000;

#[derive(Clone, Default, PartialEq)]
pub struct Mic { pub id: u64, pub name: String, pub label: String, pub volume: f32, pub muted: bool, pub ports: Vec<Port> }

/// One physical input of a sound card. A laptop mic and a plugged-in headset are often two ports of one source.
#[derive(Clone, Default, PartialEq)]
pub struct Port { pub label: String, pub active: bool, pub available: bool, device: u64, index: u64, slot: u64 }

fn port_label(name: &str, description: &str) -> String {
    if name.contains("internal-mic") { "Built-in mic".into() }
    else if name.contains("headset-mic") || name.contains("headphone-mic") || name.ends_with("analog-input-mic") { "Headphone mic".into() }
    else { description.into() }
}

fn ports(objs: &[Value], node: &Value) -> Vec<Port> {
    let (Some(device), Some(slot)) = (node["device.id"].as_u64(), node["card.profile.device"].as_u64()) else { return vec![] };
    let Some(dev) = objs.iter().find(|o| o["id"] == device) else { return vec![] };
    let list = |k: &str| dev["info"]["params"][k].as_array().cloned().unwrap_or_default();
    let active = list("Route").iter().find(|r| r["direction"] == "Input" && r["device"] == slot).and_then(|r| r["index"].as_u64());
    list("EnumRoute").iter()
        .filter(|r| r["direction"] == "Input" && r["devices"].as_array().is_some_and(|d| d.iter().any(|x| *x == slot)))
        .filter_map(|r| {
            let index = r["index"].as_u64()?;
            let label = port_label(r["name"].as_str().unwrap_or(""), r["description"].as_str().unwrap_or("Microphone"));
            Some(Port { label, active: Some(index) == active, available: r["available"] != "no", device, index, slot })
        }).collect()
}

#[derive(Clone, Default)]
pub struct State {
    pub filter: Option<Filter>,
    pub mics: Vec<Mic>,
    pub default_mic: String,
    pub used_by: Vec<String>,
}
#[derive(Clone, PartialEq)]
pub struct Filter { pub input: u64, pub output: u64, pub group: String, pub enabled: bool, pub values: Values }

impl State { pub fn mic(&self) -> Option<&Mic> { self.mics.iter().find(|m| m.name == self.default_mic) } }

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let o = Command::new(cmd).args(args).stdin(Stdio::null()).output().map_err(|e| format!("Can't run {cmd}: {e}"))?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) }
    else { Err(format!("{cmd} failed: {}", String::from_utf8_lossy(&o.stderr).trim())) }
}

pub fn read_state() -> Result<State, String> {
    parse(&serde_json::from_str(&run("pw-dump", &[])?).map_err(|e| format!("pw-dump: {e}"))?)
}

fn parse(dump: &Value) -> Result<State, String> {
    let objs = dump.as_array().ok_or("pw-dump: unexpected output")?;
    let props = |o: &Value| o["info"]["props"].clone();
    let node = |name: &str| objs.iter().find(|o| o["info"]["props"]["node.name"] == name);
    let meta = |name: &str| objs.iter().find(|o| o["props"]["metadata.name"] == name).and_then(|o| o["metadata"].as_array().cloned()).unwrap_or_default();
    let mut s = State::default();

    for m in meta("default") {
        if m["key"] == "default.audio.source" { s.default_mic = m["value"]["name"].as_str().unwrap_or_default().into(); }
    }
    if let (Some(i), Some(o)) = (node("video_mic.in"), node("video_mic")) {
        let output = o["id"].as_u64().unwrap_or(0);
        let truthy = |v: &Value| v == &Value::Bool(true) || v == "true";
        let mut disabled = truthy(&props(o)["filter.smart.disabled"]);
        for m in meta("filters") {
            if m["subject"] == output && m["key"] == "filter.smart.disabled" { disabled = truthy(&m["value"]); }
        }
        let mut values = crate::settings::defaults();
        for ctl in i["info"]["params"]["Props"].as_array().into_iter().flatten() {
            for kv in ctl["params"].as_array().map(|a| a.chunks(2)).into_iter().flatten() {
                if let [k, v] = kv && let (Some(n), Some(x)) = (PARAMS.iter().position(|p| k == p.control), v.as_f64()) { values[n] = x as f32; }
            }
        }
        s.filter = Some(Filter { input: i["id"].as_u64().unwrap_or(0), output, group: props(o)["node.link-group"].as_str().unwrap_or_default().into(), enabled: !disabled, values });
        for l in objs.iter().filter(|l| l["info"]["output-node-id"] == output) {
            let Some(app) = objs.iter().find(|n| n["id"] == l["info"]["input-node-id"]) else { continue };
            let p = props(app);
            let name = p["application.name"].as_str().or(p["node.name"].as_str()).unwrap_or("An app").to_string();
            if !p["node.name"].as_str().unwrap_or("").starts_with("video_mic") && !s.used_by.contains(&name) { s.used_by.push(name); }
        }
    }
    for o in objs {
        let p = props(o);
        if p["media.class"] != "Audio/Source" || p["node.name"] == "video_mic" { continue }
        let vol = o["info"]["params"]["Props"].as_array().into_iter().flatten().find(|v| v["channelVolumes"].is_array());
        let name = p["node.name"].as_str().unwrap_or_default().to_string();
        let ports = ports(objs, &p);
        let card = p["node.description"].as_str().unwrap_or(&name);
        // The card name says nothing about which of its mics is live, so prefer the port.
        let label = ports.iter().find(|x| x.active).map_or(card.to_string(), |x| if ports.len() > 1 { x.label.clone() } else { card.to_string() });
        s.mics.push(Mic {
            id: o["id"].as_u64().unwrap_or(0),
            label,
            ports,
            // PipeWire stores linear gain; volume sliders are its cube root.
            volume: vol.and_then(|v| v["channelVolumes"][0].as_f64()).unwrap_or(1.0).cbrt() as f32,
            muted: vol.is_some_and(|v| v["mute"] == true),
            name,
        });
    }
    Ok(s)
}

pub fn set_values(f: &Filter, v: &Values) -> Result<(), String> {
    let list: String = PARAMS.iter().zip(v).map(|(p, x)| format!("\"{}\" {x:.4} ", p.control)).collect();
    run("pw-cli", &["s", &f.input.to_string(), "Props", &format!("{{ params = [ {list}] }}")]).map(drop)
}
pub fn set_enabled(f: &Filter, on: bool) -> Result<(), String> {
    run("pw-metadata", &["-n", "filters", &f.output.to_string(), "filter.smart.disabled", if on { "false" } else { "true" }, "Spa:String:JSON"]).map(drop)
}

pub enum Cmd {
    Apply(Settings),
    SetMic(u64),
    /// Use this port of the source with this id.
    SetPort(u64, Port),
    /// None: follow whichever mic the system prefers.
    AutoMic,
    Volume(u64, f32),
    Mute(u64, bool),
    Start,
    Quit,
}

#[derive(Default)]
pub struct Shared { pub state: State, pub error: Option<String>, pub polled: bool }

pub struct Backend { pub shared: Arc<Mutex<Shared>>, tx: mpsc::Sender<Cmd>, thread: Option<JoinHandle<()>> }

impl Backend {
    pub fn start(initial: Settings, wake: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (tx, rx) = mpsc::channel();
        let out = shared.clone();
        let thread = thread::spawn(move || worker(rx, out, initial, wake));
        Self { shared, tx, thread: Some(thread) }
    }
    pub fn send(&self, c: Cmd) { let _ = self.tx.send(c); }
}
impl Drop for Backend {
    fn drop(&mut self) { self.send(Cmd::Quit); if let Some(t) = self.thread.take() { let _ = t.join(); } }
}

fn worker(rx: mpsc::Receiver<Cmd>, out: Arc<Mutex<Shared>>, mut current: Settings, wake: impl Fn()) {
    let (mut save_at, mut poll_at) = (None::<Instant>, Instant::now());
    let mut quit = false;
    while !quit {
        let due = save_at.map_or(poll_at, |s| s.min(poll_at));
        let mut cmds: Vec<Cmd> = rx.recv_timeout(due.saturating_duration_since(Instant::now())).into_iter().collect();
        cmds.extend(rx.try_iter());
        // Dragging a slider sends many updates; only the newest of each kind matters.
        let (mut apply, mut volume, mut result) = (None, None, Ok(()));
        for c in cmds {
            let r = match c {
                Cmd::Apply(s) => { apply = Some(s); Ok(()) }
                Cmd::Volume(id, v) => { volume = Some((id, v)); Ok(()) }
                Cmd::SetMic(id) => run("wpctl", &["set-default", &id.to_string()]).map(drop),
                Cmd::SetPort(id, p) => run("pw-cli", &["s", &p.device.to_string(), "Route", &format!("{{ index: {}, device: {}, save: true }}", p.index, p.slot)])
                    .and_then(|_| run("wpctl", &["set-default", &id.to_string()])).map(drop),
                Cmd::AutoMic => run("wpctl", &["clear-default", "1"]).map(drop),
                Cmd::Mute(id, m) => run("wpctl", &["set-mute", &id.to_string(), if m { "1" } else { "0" }]).map(drop),
                Cmd::Start => crate::setup::install(&current),
                Cmd::Quit => { quit = true; Ok(()) }
            };
            result = result.and(r);
            poll_at = Instant::now() + Duration::from_millis(150);
        }
        if let Some((id, v)) = volume { result = result.and(run("wpctl", &["set-volume", &id.to_string(), &format!("{v:.3}")]).map(drop)); }
        if let Some(s) = apply {
            let filter = out.lock().unwrap().state.filter.clone();
            if let Some(f) = filter {
                result = result.and(set_values(&f, &s.values));
                if s.enabled != current.enabled || s.enabled != f.enabled { result = result.and(set_enabled(&f, s.enabled)); }
            }
            current = s;
            save_at = Some(Instant::now() + Duration::from_millis(500));
        }
        if save_at.is_some_and(|t| quit || t <= Instant::now()) {
            save_at = None;
            result = result.and(current.save().map_err(|e| format!("Can't save settings: {e}")));
        }
        if !quit && poll_at <= Instant::now() {
            let r = read_state();
            poll_at = Instant::now() + Duration::from_millis(1200);
            let mut o = out.lock().unwrap();
            o.polled = true;
            match r { Ok(s) => o.state = s, Err(e) => result = result.and(Err(e)) }
        }
        if let Err(e) = result { out.lock().unwrap().error = Some(e); }
        wake();
    }
}

/// Listens to one point in the chain for the meters and the test recording.
pub struct Tap { child: Child, pub data: Arc<Mutex<TapData>> }
#[derive(Default)]
pub struct TapData { pub peak: f32, pub recording: bool, pub samples: Vec<f32>, pub ended: bool }

impl Tap {
    /// Sound straight from the active mic. Joining the filter's own link group makes
    /// WirePlumber connect this stream before the filter instead of after it. While the filter is
    /// off that group gets no mic at all, but then the default mic is already the plain one.
    pub fn raw(f: &Filter) -> Result<Self, String> { 
        let group = if f.enabled { format!("node.link-group={}", f.group) } else { String::new() };
        Self::open(&format!("{{ node.name=video_mic.tap_raw {group} }}"), &[])
    }
    pub fn processed() -> Result<Self, String> { Self::open("{ node.name=video_mic.tap_out }", &["--target", "video_mic"]) }

    fn open(props: &str, extra: &[&str]) -> Result<Self, String> {
        let mut child = Command::new("pw-record")
            .args(["-P", props, "--latency", "20ms", "--raw", "--format", "f32", "--channels", "1", "--rate", "48000"]).args(extra).arg("-")
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("Can't run pw-record: {e}"))?;
        let mut pipe = child.stdout.take().unwrap();
        let data = Arc::new(Mutex::new(TapData::default()));
        let d = data.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 480 * 4];
            while pipe.read_exact(&mut buf).is_ok() {
                let mut d = d.lock().unwrap();
                for b in buf.as_chunks::<4>().0 {
                    let x = f32::from_le_bytes(*b);
                    d.peak = d.peak.max(x.abs());
                    if d.recording { d.samples.push(x); }
                }
            }
            d.lock().unwrap().ended = true;
        });
        Ok(Self { child, data })
    }
    /// Highest level since the last call.
    pub fn take_peak(&self) -> f32 { std::mem::take(&mut self.data.lock().unwrap().peak) }
    pub fn ended(&self) -> bool { self.data.lock().unwrap().ended }
    pub fn record(&self, on: bool) -> Vec<f32> {
        let mut d = self.data.lock().unwrap();
        d.recording = on;
        std::mem::take(&mut d.samples)
    }
}
impl Drop for Tap { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); } }

/// Raw speech level (as measured by `speech_level`) that the default settings are tuned for.
pub const SPEECH_TARGET: f32 = -36.0;

/// Speech level in dB, ignoring pauses and low rumble. None if nobody seems to be talking.
pub fn speech_level(x: &[f32]) -> Option<f32> {
    let (mut lp, k) = (0.0f32, 1.0 - (-std::f32::consts::TAU * 150.0 / RATE as f32).exp());
    let hp: Vec<f32> = x.iter().map(|s| { lp += k * (s - lp); s - lp }).collect();
    let pow: Vec<f32> = hp.chunks_exact(RATE / 10).map(|b| b.iter().map(|s| s * s).sum::<f32>() / b.len() as f32).collect();
    if pow.len() < 15 { return None }
    let mut sorted = pow.clone();
    sorted.sort_by(f32::total_cmp);
    let db = |p: f32| 10.0 * (p + 1e-12).log10();
    let (top, low) = (db(sorted[sorted.len() * 9 / 10]), db(sorted[sorted.len() / 10]));
    if top < -75.0 || top - low < 6.0 { return None }
    let loud: Vec<f32> = pow.into_iter().filter(|p| db(*p) > top - 15.0).collect();
    Some(db(loud.iter().sum::<f32>() / loud.len() as f32))
}

pub fn wav(samples: &[f32]) -> Vec<u8> {
    let n = (samples.len() * 2) as u32;
    let mut o = Vec::with_capacity(44 + n as usize);
    o.extend(b"RIFF"); o.extend((36 + n).to_le_bytes()); o.extend(b"WAVEfmt "); o.extend(16u32.to_le_bytes());
    o.extend(1u16.to_le_bytes()); o.extend(1u16.to_le_bytes()); o.extend((RATE as u32).to_le_bytes()); o.extend((RATE as u32 * 2).to_le_bytes());
    o.extend(2u16.to_le_bytes()); o.extend(16u16.to_le_bytes()); o.extend(b"data"); o.extend(n.to_le_bytes());
    for s in samples { o.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()); }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    fn talk(gain: f32) -> Vec<f32> {
        (0..RATE * 4).map(|i| { let t = i as f32 / RATE as f32; let on = (t * 2.0) as u32 % 3 != 0; gain * (t * 440.0 * std::f32::consts::TAU).sin() * if on { 1.0 } else { 0.01 } }).collect()
    }
    #[test]
    fn speech_level_tracks_gain() {
        let (a, b) = (speech_level(&talk(0.1)).unwrap(), speech_level(&talk(0.01)).unwrap());
        assert!((a - b - 20.0).abs() < 0.2, "{a} {b}");
    }
    #[test]
    fn names_the_port_that_is_plugged_in() {
        let dump = |live: u64| serde_json::json!([
            { "id": 5, "info": { "props": { "media.class": "Audio/Device" }, "params": {
                "EnumRoute": [
                    { "index": 0, "direction": "Input", "devices": [0], "name": "analog-input-internal-mic", "description": "Internal Microphone", "available": if live == 0 { "unknown" } else { "no" } },
                    { "index": 1, "direction": "Input", "devices": [0], "name": "analog-input-mic", "description": "Microphone", "available": if live == 1 { "yes" } else { "no" } },
                    { "index": 2, "direction": "Output", "devices": [0], "name": "analog-output-speaker", "description": "Speakers", "available": "yes" } ],
                "Route": [ { "index": live, "direction": "Input", "device": 0 } ] } } },
            { "id": 6, "info": { "props": { "media.class": "Audio/Source", "node.name": "card", "node.description": "Built-in Audio", "device.id": 5, "card.profile.device": 0 }, "params": {} } },
            { "id": 7, "info": { "props": { "media.class": "Audio/Source", "node.name": "usb", "node.description": "USB Mic" }, "params": {} } }
        ]);
        let s = parse(&dump(1)).unwrap();
        assert_eq!((s.mics[0].label.as_str(), s.mics[0].ports.len(), s.mics[1].label.as_str()), ("Headphone mic", 2, "USB Mic"));
        assert!(!s.mics[0].ports[0].available);
        assert_eq!(parse(&dump(0)).unwrap().mics[0].label, "Built-in mic");
    }
    #[test]
    fn silence_and_steady_noise_are_not_speech() {
        assert_eq!(speech_level(&vec![0.0; RATE * 4]), None);
        assert_eq!(speech_level(&(0..RATE * 4).map(|i| if i % 7 < 3 { 0.05 } else { -0.05 }).collect::<Vec<_>>()), None);
    }
}
