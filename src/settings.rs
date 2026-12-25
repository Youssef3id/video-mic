//! Sound settings: the list of controls, presets, and the files they are saved in.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::PathBuf};

pub struct Param {
    pub key: &'static str,
    /// "node:control" in the PipeWire filter graph.
    pub control: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    /// Value used by the Studio preset.
    pub default: f32,
    pub step: f64,
    pub advanced: bool,
}

const fn p(key: &'static str, control: &'static str, label: &'static str, hint: &'static str, unit: &'static str,
           range: (f32, f32), default: f32, step: f64, advanced: bool) -> Param {
    Param { key, control, label, hint, unit, min: range.0, max: range.1, default, step, advanced }
}

pub const PARAMS: [Param; 12] = [
    p("noise", "denoise:Attenuation Limit (dB)", "Noise removal", "How much background noise is removed. 100 removes all it can, 0 leaves it.", " dB", (0.0, 100.0), 100.0, 1.0, false),
    p("body", "mud:Gain", "Body", "Low part of the voice. Up is warmer, down is less boomy.", " dB", (-8.0, 8.0), -2.0, 0.5, false),
    p("clarity", "clarity:Gain", "Clarity", "Makes words crisper. Too much sounds harsh.", " dB", (-6.0, 8.0), 2.5, 0.5, false),
    p("ratio", "comp:Ratio (1:n)", "Evenness", "Brings loud and quiet words closer together.", " : 1", (1.0, 10.0), 5.0, 0.5, false),
    p("loudness", "loud:Input gain (dB)", "Loudness", "How loud other people hear you.", " dB", (0.0, 20.0), 15.5, 0.5, false),
    p("low_cut", "lowcut:Freq", "Low cut", "Removes rumble and desk bumps below this pitch.", " Hz", (40.0, 250.0), 80.0, 5.0, true),
    p("boost", "level:Input gain (dB)", "Voice boost", "Gain before the voice is evened out.", " dB", (0.0, 20.0), 14.0, 0.5, true),
    p("threshold", "comp:Threshold level (dB)", "Evenness starts at", "Words louder than this are turned down.", " dB", (-30.0, 0.0), -28.0, 1.0, true),
    p("attack", "comp:Attack time (ms)", "Attack", "How fast loud words are turned down.", " ms", (1.5, 100.0), 1.5, 0.5, true),
    p("release", "comp:Release time (ms)", "Release", "How fast the level comes back up.", " ms", (20.0, 500.0), 60.0, 5.0, true),
    p("post", "denoise:Post Filter Beta", "Extra noise cleanup", "Pushes leftover noise down further. Can dull the voice.", "", (0.0, 0.05), 0.02, 0.005, true),
    p("ceiling", "loud:Limit (dB)", "Peak limit", "The sound never goes above this level.", " dB", (-12.0, -1.0), -2.0, 0.5, true),
];

pub type Values = [f32; PARAMS.len()];
pub fn defaults() -> Values { std::array::from_fn(|i| PARAMS[i].default) }

fn with(changes: &[(&str, f32)]) -> Values {
    let mut v = defaults();
    for (k, x) in changes {
        let i = PARAMS.iter().position(|p| p.key == *k).expect("unknown setting in preset");
        v[i] = *x;
    }
    v
}

pub fn builtin_presets() -> Vec<(String, Values)> {
    vec![
        ("Studio".into(), defaults()),
        ("Natural".into(), with(&[("noise", 24.0), ("post", 0.0), ("body", 0.0), ("clarity", 1.0), ("ratio", 2.5), ("loudness", 14.0)])),
        ("Noisy room".into(), with(&[("post", 0.04), ("low_cut", 120.0), ("body", -3.0), ("clarity", 3.5)])),
        ("Warm".into(), with(&[("low_cut", 60.0), ("body", 2.5), ("clarity", 2.0)])),
    ]
}

pub fn same(a: &Values, b: &Values) -> bool { a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.004) }

type Map = BTreeMap<String, f32>;
fn to_map(v: &Values) -> Map { PARAMS.iter().zip(v).map(|(p, x)| (p.key.to_string(), *x)).collect() }
fn from_map(m: &Map) -> Values {
    std::array::from_fn(|i| { let p = &PARAMS[i]; m.get(p.key).copied().filter(|x| x.is_finite()).unwrap_or(p.default).clamp(p.min, p.max) })
}

#[derive(Serialize, Deserialize)]
struct Stored { enabled: bool, values: Map, #[serde(default)] presets: BTreeMap<String, Map> }

#[derive(Clone, PartialEq)]
pub struct Settings { pub enabled: bool, pub values: Values, pub presets: BTreeMap<String, Values> }

impl Default for Settings {
    fn default() -> Self { Self { enabled: true, values: defaults(), presets: BTreeMap::new() } }
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("HOME is not set")).join(".config"))
}
fn settings_path() -> PathBuf { config_dir().join("video-mic/settings.json") }
pub fn filter_path() -> PathBuf { config_dir().join("pipewire/filter-chain.conf.d/video-mic.conf") }

pub fn write_atomic(path: PathBuf, text: &str) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)
}

impl Settings {
    /// None when nothing was saved yet. An unreadable file is an error, so it is never silently replaced.
    pub fn load() -> Result<Option<Self>, String> {
        let text = match fs::read_to_string(settings_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("Can't read saved settings: {e}")),
        };
        let s: Stored = serde_json::from_str(&text).map_err(|e| format!("{} is damaged: {e}", settings_path().display()))?;
        Ok(Some(Self { enabled: s.enabled, values: from_map(&s.values), presets: s.presets.iter().map(|(k, v)| (k.clone(), from_map(v))).collect() }))
    }

    /// Saves the app settings and the PipeWire file that is used at login.
    pub fn save(&self) -> io::Result<()> {
        let s = Stored { enabled: self.enabled, values: to_map(&self.values), presets: self.presets.iter().map(|(k, v)| (k.clone(), to_map(v))).collect() };
        write_atomic(settings_path(), &serde_json::to_string_pretty(&s)?)?;
        write_atomic(filter_path(), &self.filter_conf())
    }

    pub fn filter_conf(&self) -> String {
        let ctl = |node: &str| -> String {
            PARAMS.iter().zip(&self.values).filter_map(|(p, v)| {
                let (n, c) = p.control.split_once(':')?;
                (n == node).then(|| format!("\"{c}\" = {v:.4} "))
            }).collect()
        };
        format!(r#"# Written by the Video Mic app. Change settings there; edits here are overwritten.
# Smart filter: sits between whichever mic is the default and the apps using it.
context.modules = [
  {{ name = libpipewire-module-filter-chain flags = [ nofail ]
    args = {{
      node.description = "Video Mic"
      media.name = "Video Mic"
      filter.graph = {{
        nodes = [
          {{ type = ladspa name = denoise plugin = libdeep_filter_ladspa label = deep_filter_mono control = {{ {denoise}}} }}
          {{ type = builtin name = lowcut label = bq_highpass control = {{ {lowcut}"Q" = 0.707 }} }}
          {{ type = builtin name = mud label = bq_peaking control = {{ "Freq" = 300 "Q" = 1.0 {mud}}} }}
          {{ type = builtin name = clarity label = bq_peaking control = {{ "Freq" = 3500 "Q" = 1.2 {clarity}}} }}
          {{ type = ladspa name = level plugin = fast_lookahead_limiter_1913 label = fastLookaheadLimiter control = {{ {level}"Limit (dB)" = -6 "Release time (s)" = 0.06 }} }}
          {{ type = ladspa name = comp plugin = sc4m_1916 label = sc4m control = {{ "RMS/peak" = 0.3 {comp}"Knee radius (dB)" = 4.5 "Makeup gain (dB)" = 0 }} }}
          {{ type = ladspa name = loud plugin = fast_lookahead_limiter_1913 label = fastLookaheadLimiter control = {{ {loud}"Release time (s)" = 0.05 }} }}
        ]
        links = [
          {{ output = "denoise:Audio Out" input = "lowcut:In" }}
          {{ output = "lowcut:Out" input = "mud:In" }}
          {{ output = "mud:Out" input = "clarity:In" }}
          {{ output = "clarity:Out" input = "level:Input 1" }}
          {{ output = "clarity:Out" input = "level:Input 2" }}
          {{ output = "level:Output 1" input = "comp:Input" }}
          {{ output = "comp:Output" input = "loud:Input 1" }}
          {{ output = "comp:Output" input = "loud:Input 2" }}
        ]
        inputs = [ "denoise:Audio In" ]
        outputs = [ "loud:Output 1" ]
      }}
      audio.rate = 48000
      audio.position = [ MONO ]
      capture.props = {{ node.name = "video_mic.in" node.passive = true }}
      playback.props = {{ node.name = "video_mic" media.class = Audio/Source
                         filter.smart = true filter.smart.name = "video-mic" filter.smart.disabled = {disabled} }}
    }} }}
]
"#, denoise = ctl("denoise"), lowcut = ctl("lowcut"), mud = ctl("mud"), clarity = ctl("clarity"), level = ctl("level"),
            comp = ctl("comp"), loud = ctl("loud"), disabled = !self.enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_control_is_written_once() {
        let c = Settings::default().filter_conf();
        for p in &PARAMS {
            let (node, ctl) = p.control.split_once(':').unwrap();
            let line = c.lines().find(|l| l.contains(&format!("name = {node} "))).unwrap();
            assert_eq!(line.matches(&format!("\"{ctl}\" = ")).count(), 1, "{}", p.control);
        }
        assert_eq!(c.matches('{').count(), c.matches('}').count());
    }
    #[test]
    fn presets_are_in_range_and_round_trip() {
        for (n, v) in builtin_presets() {
            for (p, x) in PARAMS.iter().zip(v) { assert!((p.min..=p.max).contains(&x), "{n} {}", p.key); }
            assert!(same(&from_map(&to_map(&v)), &v));
        }
    }
    #[test]
    fn bad_saved_values_are_clamped() {
        let m = Map::from([("loudness".into(), 900.0)]);
        assert_eq!(from_map(&m)[4], 20.0);
    }
}
