use crate::{
    audio::{self, Backend, Cmd, State, Tap},
    settings::{PARAMS, Settings, Values, builtin_presets, same},
};
use eframe::egui::{self, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, Ui, Vec2, vec2};
use std::{path::PathBuf, process::Child, time::{Duration, Instant}};

const BG: Color32 = Color32::from_rgb(22, 24, 29);
const CARD: Color32 = Color32::from_rgb(31, 34, 41);
const RAISED: Color32 = Color32::from_rgb(47, 51, 61);
const TEXT: Color32 = Color32::from_rgb(232, 233, 237);
const DIM: Color32 = Color32::from_rgb(158, 163, 175);
const ACCENT: Color32 = Color32::from_rgb(240, 170, 72);
const ON_ACCENT: Color32 = Color32::from_rgb(34, 24, 8);
const BAD: Color32 = Color32::from_rgb(240, 113, 103);
const SECONDS: f32 = 6.0;

pub fn open() -> Result<(), String> {
    let (settings, warning) = match Settings::load() { Ok(s) => (s, None), Err(e) => (None, Some(e)) };
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Video Mic").with_app_id("video-mic").with_inner_size([470.0, 800.0]).with_min_inner_size([420.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("video-mic", opts, Box::new(|cc| { style(&cc.egui_ctx); Ok(Box::new(App::new(cc, settings, warning))) })).map_err(|e| format!("Can't open the window: {e}"))
}

fn style(ctx: &egui::Context) {
    if let Ok(f) = std::fs::read("/usr/share/fonts/inter/InterVariable.ttf") {
        let mut d = egui::FontDefinitions::default();
        d.font_data.insert("inter".into(), std::sync::Arc::new(egui::FontData::from_owned(f)));
        d.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "inter".into());
        ctx.set_fonts(d);
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        for (t, z) in [(egui::TextStyle::Body, 14.0), (egui::TextStyle::Button, 14.0), (egui::TextStyle::Small, 12.0), (egui::TextStyle::Heading, 21.0)] {
            s.text_styles.insert(t, FontId::proportional(z));
        }
        let v = &mut s.visuals;
        v.panel_fill = BG; v.window_fill = CARD; v.extreme_bg_color = BG;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT; v.selection.stroke = Stroke::new(1.0, ON_ACCENT);
        v.slider_trailing_fill = true;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(7);
            w.bg_fill = RAISED; w.weak_bg_fill = RAISED; w.expansion = 0.0;
            w.bg_stroke = Stroke::NONE;
        }
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(60, 65, 77);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, DIM);
        v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    });
}

#[derive(PartialEq, Clone, Copy)]
enum Job { None, Level(Instant), Test(Instant) }

struct App {
    backend: Backend,
    s: Settings,
    state: State,
    edited: Instant,
    /// Volume being dragged, kept until PipeWire reports it back.
    volume: Option<(u64, f32, Instant)>,
    /// Filter state they were opened for, plain mic, and processed sound (only while the effect is on).
    taps: Option<((String, bool), Tap, Option<Tap>)>,
    retry_taps: Instant,
    meters: [f32; 2],
    last_frame: Instant,
    job: Job,
    /// The mic the current recording started on, so a level is never applied to a different one.
    job_mic: (String, String),
    clips: Vec<PathBuf>,
    player: Option<(usize, Child)>,
    note: Option<(String, bool)>,
    preset_name: String,
    first_sync: bool,
    screenshot: Option<(PathBuf, Instant)>,
    demo: Option<String>,
}

impl App {
    fn new(cc: &eframe::CreationContext, saved: Option<Settings>, warning: Option<String>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let s = saved.unwrap_or_default();
        let now = Instant::now();
        let demo = std::env::var("VIDEO_MIC_DEMO").ok();
        Self {
            backend: Backend::start(s.clone(), move || ctx.request_repaint()),
            s, state: State::default(), edited: now, volume: None, taps: None, retry_taps: now, meters: [-60.0; 2], last_frame: now,
            job: Job::None, job_mic: Default::default(), clips: vec![], player: None, note: warning.map(|w| (w, true)), preset_name: String::new(), first_sync: true,
            screenshot: std::env::var_os("VIDEO_MIC_SCREENSHOT").map(|p| (p.into(), now + Duration::from_secs(if demo.is_some() { 9 } else { 3 }))),
            demo,
        }
    }

    fn apply(&mut self) { self.edited = Instant::now(); self.backend.send(Cmd::Apply(self.s.clone())); }

    fn sync(&mut self) {
        {
            let mut sh = self.backend.shared.lock().unwrap();
            self.state = sh.state.clone();
            if let Some(e) = sh.error.take() { self.note = Some((e, true)); }
            if !sh.polled { return }
        }
        // The live filter is the truth: the command line or a restart may have changed it.
        if let Some(f) = &self.state.filter && (self.first_sync || self.edited.elapsed() > Duration::from_secs(3)) {
            self.first_sync = false;
            if !same(&f.values, &self.s.values) { self.s.values = f.values; }
            self.s.enabled = f.enabled;
        }
        if self.volume.is_some_and(|v| v.2.elapsed() > Duration::from_secs(2)) { self.volume = None; }

        let group = self.state.filter.as_ref().map(|f| (f.group.clone(), f.enabled));
        let switched = self.job != Job::None && self.job_mic != self.mic_key();
        let stale = switched || self.taps.as_ref().is_some_and(|(g, a, b)| Some(g) != group.as_ref() || a.ended() || b.as_ref().is_some_and(Tap::ended));
        if stale { self.taps = None; self.retry_taps = Instant::now() + Duration::from_millis(300); if self.job != Job::None { self.job = Job::None; self.note = Some(("The mic or the effect changed while recording. Try again.".into(), true)); } }
        if self.taps.is_none() && self.retry_taps <= Instant::now() && let Some(f) = &self.state.filter {
            match (Tap::raw(f), f.enabled.then(Tap::processed).transpose()) {
                (Ok(a), Ok(b)) => self.taps = Some(((f.group.clone(), f.enabled), a, b)),
                (Err(e), _) | (_, Err(e)) => { self.note = Some((e, true)); self.retry_taps = Instant::now() + Duration::from_secs(10); }
            }
        }
        let fall = 40.0 * self.last_frame.elapsed().as_secs_f32();
        self.last_frame = Instant::now();
        let peaks = self.taps.as_ref().map_or([0.0; 2], |(_, a, b)| { let p = a.take_peak(); [p, b.as_ref().map_or(p, Tap::take_peak)] });
        for (m, p) in self.meters.iter_mut().zip(peaks) { *m = (20.0 * (p + 1e-6).log10()).max(*m - fall).clamp(-60.0, 0.0); }
        if self.player.as_mut().is_some_and(|(_, c)| !matches!(c.try_wait(), Ok(None))) { self.player = None; }
        self.finish_job();
    }

    fn mic_key(&self) -> (String, String) { self.state.mic().map(|m| (m.name.clone(), m.label.clone())).unwrap_or_default() }

    fn begin(&mut self, job: Job) {
        let Some((_, a, b)) = &self.taps else { return };
        a.record(true); if let Some(b) = b { b.record(true); }
        if let Some((_, mut c)) = self.player.take() { let _ = c.kill(); let _ = c.wait(); }
        self.job = job; self.note = None;
        self.job_mic = self.mic_key();
    }

    fn finish_job(&mut self) {
        let (Job::Level(t) | Job::Test(t)) = self.job else { return };
        if t.elapsed().as_secs_f32() < SECONDS { return }
        let Some((_, a, b)) = &self.taps else { return };
        let (raw, out) = (a.record(false), b.as_ref().map(|b| b.record(false)));
        let was = std::mem::replace(&mut self.job, Job::None);
        if matches!(was, Job::Test(_)) {
            let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
            let clips: Vec<_> = std::iter::once(("video-mic-original.wav", raw)).chain(out.map(|o| ("video-mic-processed.wav", o))).map(|(n, x)| (dir.join(n), x)).collect();
            match clips.iter().try_for_each(|(p, x)| std::fs::write(p, audio::wav(x))) {
                Ok(()) => { self.clips = clips.into_iter().map(|c| c.0).collect(); self.play(self.clips.len() - 1); }
                Err(e) => self.note = Some((format!("Can't save the test recording: {e}"), true)),
            }
            return;
        }
        let Some(m) = self.state.mic().cloned() else { return };
        self.note = Some(match audio::speech_level(&raw) {
            None => ("I didn't hear clear speech, so nothing changed. Try again and talk the whole time.".into(), true),
            Some(l) => {
                let diff = audio::SPEECH_TARGET - l;
                let v = (m.volume.max(0.02) * 10f32.powf(diff / 60.0)).clamp(0.05, 1.0);
                if diff.abs() < 2.0 { ("The level is already right for this mic.".into(), false) }
                else {
                    self.set_volume(m.id, v);
                    let limited = (v - m.volume * 10f32.powf(diff / 60.0)).abs() > 0.02;
                    if limited { (format!("Mic volume set to {:.0}%, the most it can do. Move closer to the mic.", v * 100.0), true) }
                    else { (format!("Mic volume changed from {:.0}% to {:.0}%.", m.volume * 100.0, v * 100.0), false) }
                }
            }
        });
    }

    fn set_volume(&mut self, id: u64, v: f32) { self.volume = Some((id, v, Instant::now())); self.backend.send(Cmd::Volume(id, v)); }

    fn play(&mut self, which: usize) {
        if let Some((n, mut c)) = self.player.take() { let _ = c.kill(); let _ = c.wait(); if n == which { return } }
        let Some(p) = self.clips.get(which) else { return };
        match std::process::Command::new("pw-play").arg(p).spawn() {
            Ok(c) => self.player = Some((which, c)),
            Err(e) => self.note = Some((format!("Can't play: {e}"), true)),
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(RichText::new("Video Mic").heading().strong());
                let apps = self.state.used_by.join(", ");
                let line = match (&self.state.filter, self.s.enabled, apps.is_empty()) {
                    (None, ..) => "Not running yet".into(),
                    (_, false, _) => "Off. Apps get your plain mic.".into(),
                    (_, true, true) => "On. No app is using it right now.".into(),
                    (_, true, false) => format!("On. In use by {apps}."),
                };
                ui.label(RichText::new(line).color(DIM));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.state.filter.is_some() { if switch(ui, &mut self.s.enabled, "Voice sound").on_hover_text("Turn off when recording something you will edit later").changed() { self.apply(); } }
                else if self.backend.shared.lock().unwrap().polled && ui.button("Set up and start").clicked() { self.backend.send(Cmd::Start); }
            });
        });
    }

    fn mic_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            let mic = self.state.mic().cloned();
            row(ui, "Microphone", "Which mic all apps use", |ui| {
                let label = mic.as_ref().map_or("No mic found".to_string(), |m| m.label.clone());
                egui::ComboBox::from_id_salt("mic").width(ui.available_width()).truncate().selected_text(label).show_ui(ui, |ui| {
                    for m in &self.state.mics {
                        let current = m.name == self.state.default_mic;
                        if m.ports.len() < 2 {
                            if ui.selectable_label(current, &m.label).clicked() { self.backend.send(Cmd::SetMic(m.id)); }
                            continue;
                        }
                        for p in &m.ports {
                            let text = if p.available || p.active { p.label.clone() } else { format!("{} (not available now)", p.label) };
                            let r = ui.add_enabled(p.available || p.active, egui::Button::selectable(current && p.active, text))
                                .on_disabled_hover_text("Not plugged in, or switched off by the computer while a headset is connected");
                            if r.clicked() { self.backend.send(if p.active { Cmd::SetMic(m.id) } else { Cmd::SetPort(m.id, p.clone()) }); }
                        }
                    }
                    ui.separator();
                    if ui.button("Choose automatically").on_hover_text("Switches when you plug in a headset").clicked() { self.backend.send(Cmd::AutoMic); }
                });
            });
            let Some(m) = mic else { return };
            row(ui, "Mic volume", "Remembered separately for each mic", |ui| {
                let mut v = self.volume.filter(|x| x.0 == m.id).map_or(m.volume, |x| x.1) * 100.0;
                if slider(ui, &mut v, 0.0..=100.0, 1.0, "%").changed() { self.set_volume(m.id, v / 100.0); }
            });
            meter(ui, "Your mic", self.meters[0], DIM);
            meter(ui, "Others hear", if self.s.enabled { self.meters[1] } else { self.meters[0] }, ACCENT);
            ui.horizontal(|ui| {
                let busy = self.job != Job::None;
                let text = if let Job::Level(t) = self.job { format!("Keep talking… {:.0}", (SECONDS - t.elapsed().as_secs_f32()).max(0.0).ceil()) } else { "Set level for me".into() };
                if ui.add_enabled(!busy && self.taps.is_some() && !m.muted, egui::Button::new(text)).on_hover_text("Talk normally for 6 seconds. Sets this mic's volume to a good level.").clicked() { self.begin(Job::Level(Instant::now())); }
                if ui.button(if m.muted { RichText::new("Unmute").color(BAD) } else { RichText::new("Mute") }).clicked() { self.backend.send(Cmd::Mute(m.id, !m.muted)); }
            });
        });
    }

    fn sound_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            let mut pick: Option<Values> = None;
            let mut delete = None;
            ui.horizontal_wrapped(|ui| {
                for (n, v) in builtin_presets() { if chip(ui, &n, same(&v, &self.s.values)).clicked() { pick = Some(v); } }
                for (n, v) in &self.s.presets {
                    let r = chip(ui, n, same(v, &self.s.values)).on_hover_text("Right-click to delete");
                    if r.clicked() { pick = Some(*v); }
                    r.context_menu(|ui| if ui.button(format!("Delete \"{n}\"")).clicked() { delete = Some(n.clone()); ui.close(); });
                }
            });
            if let Some(v) = pick { self.s.values = v; self.apply(); }
            if let Some(n) = delete { self.s.presets.remove(&n); self.apply(); }
            ui.add_space(2.0);
            self.params(ui, false);
            egui::CollapsingHeader::new("More controls").default_open(std::env::var_os("VIDEO_MIC_SCREENSHOT_ALL").is_some()).show_unindented(ui, |ui| self.params(ui, true));

            let known = builtin_presets().iter().any(|(_, v)| same(v, &self.s.values)) || self.s.presets.values().any(|v| same(v, &self.s.values));
            if !known {
                ui.horizontal(|ui| {
                    let edit = ui.add(egui::TextEdit::singleline(&mut self.preset_name).hint_text("Name this sound").desired_width(180.0).char_limit(24).margin(Margin::symmetric(8, 6)));
                    let name = self.preset_name.trim().to_string();
                    let ok = !name.is_empty() && !builtin_presets().iter().any(|(n, _)| n.eq_ignore_ascii_case(&name));
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.add_enabled(ok, egui::Button::new("Save preset")).clicked() || enter) && ok {
                        self.s.presets.insert(name, self.s.values); self.preset_name.clear(); self.apply();
                    }
                });
            }
        });
    }

    fn params(&mut self, ui: &mut Ui, advanced: bool) {
        let mut changed = false;
        for (p, v) in PARAMS.iter().zip(self.s.values.iter_mut()).filter(|(p, _)| p.advanced == advanced) {
            row(ui, p.label, p.hint, |ui| {
                let r = slider(ui, v, p.min..=p.max, p.step, p.unit).on_hover_text("Double-click to reset");
                changed |= r.changed();
                if r.double_clicked() { *v = p.default; changed = true; }
            });
        }
        if changed { self.apply(); }
    }

    fn test_card(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.label(RichText::new("Hear yourself").strong());
            if !self.s.enabled { ui.label(RichText::new("Turn the effect on to compare it with your plain mic.").color(DIM)); }
            ui.horizontal(|ui| {
                let text = if let Job::Test(t) = self.job { format!("Recording… {:.0}", (SECONDS - t.elapsed().as_secs_f32()).max(0.0).ceil()) } else { "Record 6 seconds".into() };
                if ui.add_enabled(self.job == Job::None && self.taps.is_some(), egui::Button::new(text)).clicked() { self.begin(Job::Test(Instant::now())); }
                if !self.clips.is_empty() && self.job == Job::None {
                    for (i, n) in [(1, "With effect"), (0, "Plain mic")] {
                        if i >= self.clips.len() { continue }
                        if chip(ui, n, self.player.as_ref().is_some_and(|p| p.0 == i)).on_hover_text("Click to play or stop").clicked() { self.play(i); }
                    }
                }
            });
        });
    }

    fn take_screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, at)) = self.screenshot.clone() else { return };
        if at > Instant::now() { return }
        self.screenshot = None;
        let done = ctx.clone();
        ctx.request_screenshot(move |img| {
            let mut o = format!("P6 {} {} 255\n", img.resolution()[0], img.resolution()[1]).into_bytes();
            o.extend(img.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]));
            if let Err(e) = std::fs::write(path, o) { eprintln!("screenshot: {e}"); }
            done.send_viewport_cmd(egui::ViewportCommand::Close);
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.sync();
        let ctx = ui.ctx().clone();
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(16))).show(ui, |ui| {
            self.header(ui);
            ui.add_space(6.0);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some((n, bad)) = self.note.clone() {
                    ui.horizontal(|ui| {
                        if ui.small_button("Dismiss").clicked() { self.note = None; }
                        ui.add(egui::Label::new(RichText::new(n).color(if bad { BAD } else { ACCENT })).wrap());
                    });
                }
                self.mic_card(ui);
                self.sound_card(ui);
                self.test_card(ui);
            });
        });
        // Used by the self-test together with VIDEO_MIC_SCREENSHOT: press a button on its own.
        if self.taps.is_some() && let Some(j) = self.demo.take() {
            self.begin(if j == "level" { Job::Level(Instant::now()) } else { Job::Test(Instant::now()) });
        }
        self.take_screenshot(&ctx);
        ctx.request_repaint_after(Duration::from_millis(40));
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some((_, c)) = &mut self.player { let _ = c.kill(); let _ = c.wait(); }
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        for n in ["video-mic-original.wav", "video-mic-processed.wav"] { let _ = std::fs::remove_file(dir.join(n)); }
    }
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(CARD).corner_radius(10).inner_margin(Margin::same(14)).show(ui, |ui| { ui.set_width(ui.available_width()); add(ui) });
}

fn row(ui: &mut Ui, label: &str, hint: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(136.0, 28.0), Layout::left_to_right(Align::Center), |ui| { ui.set_min_width(136.0); ui.label(label).on_hover_text(hint) });
        add(ui);
    });
}

fn slider(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, step: f64, unit: &str) -> egui::Response {
    ui.spacing_mut().slider_width = (ui.available_width() - 82.0).max(80.0);
    let decimals = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 3 };
    ui.add(egui::Slider::new(v, range).step_by(step).fixed_decimals(decimals).suffix(unit.to_string()))
}

fn chip(ui: &mut Ui, text: &str, on: bool) -> egui::Response {
    let t = RichText::new(text).color(if on { ON_ACCENT } else { TEXT });
    ui.add(egui::Button::new(t).fill(if on { ACCENT } else { RAISED }).corner_radius(14))
}

fn meter(ui: &mut Ui, label: &str, db: f32, color: Color32) {
    row(ui, label, "Peak level", |ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new((ui.available_width() - 74.0).max(80.0), 8.0), Sense::hover());
        ui.painter().rect_filled(r, 4.0, RAISED);
        let mut f = r;
        f.set_width(r.width() * ((db + 60.0) / 60.0).clamp(0.0, 1.0));
        ui.painter().rect_filled(f, 4.0, if db > -1.0 { BAD } else { color });
        let t = if db <= -59.5 { "silent".to_string() } else { format!("{db:.0} dB") };
        ui.label(RichText::new(t).small().color(DIM));
    });
}

fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> egui::Response {
    let (r, mut resp) = ui.allocate_exact_size(vec2(56.0, 30.0), Sense::click());
    if resp.clicked() { *on = !*on; resp.mark_changed(); }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, name));
    let t = ui.ctx().animate_bool(resp.id, *on);
    ui.painter().rect_filled(r, 15.0, if *on { ACCENT } else { RAISED });
    if resp.has_focus() { ui.painter().rect_stroke(r.expand(2.0), 17.0, Stroke::new(1.5, TEXT), egui::StrokeKind::Outside); }
    let x = egui::lerp(r.left() + 15.0..=r.right() - 15.0, t);
    ui.painter().circle_filled(egui::pos2(x, r.center().y), 11.0, if *on { ON_ACCENT } else { DIM });
    resp
}
