//! The Voice tab: voice chat's settings on the game's settings screen.
//!
//! - **Voice chat:** how the player talks (push-to-talk, open mic, or voice off), how far the
//!   voice carries (whisper, normal, shout; a server's voice resource can change it), how loud
//!   open mic needs them to be, the other players' volume, the microphone's volume, and a test
//!   sound.
//! - **Devices:** the microphone and the headphones or speakers, by a short form of their Windows
//!   names ("Default" follows Windows), and a meter of what the microphone hears now.
//!
//! A change is used at once and saved to `<data-mp>\voice-settings.txt` (`key = value` lines),
//! read back at the next start. The push-to-talk key is on the Key Binds tab.

use americasm_proto::VoiceRange;
use americasm_voice::tuning;

use super::pages::{self, Kind, Page, Row, Section};
use super::words::{self, Words};
use crate::runtime::VoiceSettingsView;

pub const PAGE: &str = "voice";
/// The saved settings.
const SAVED: &str = "voice-settings.txt";
/// A list names at most this many options (the screen's own limit).
const MAX_OPTIONS: usize = 16;
/// Open mic's level: steps of this much RMS (1 to 20).
const LEVEL_STEP: f32 = 0.005;
/// The volumes: steps of 0.1 (voices, 0 to 2) and 0.2 (microphone, 0 to 4).
const VOLUME_STEP: f32 = 0.1;
const MIC_STEP: f32 = 0.2;
/// The sliders' top.
const SLIDER_MAX: u32 = 20;
/// The meter's top, and how much it magnifies the microphone's RMS (speech sits well below 1).
const METER_MAX: u32 = 20;
const METER_SCALE: f32 = 4.0;
/// The most a device's name shows (more wraps the row).
const NAME_MAX: usize = 20;

/// How the player talks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    PushToTalk,
    OpenMic,
    Off,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::PushToTalk, Mode::OpenMic, Mode::Off];

    fn of(s: &VoiceSettingsView) -> Mode {
        match (s.enabled, s.open_mic) {
            (false, _) => Mode::Off,
            (true, true) => Mode::OpenMic,
            (true, false) => Mode::PushToTalk,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Mode::PushToTalk => "push_to_talk",
            Mode::OpenMic => "open_mic",
            Mode::Off => "off",
        }
    }

    fn index(self) -> u32 {
        Mode::ALL.iter().position(|m| *m == self).unwrap_or(0) as u32
    }

    fn from_index(i: u32) -> Option<Mode> {
        Mode::ALL.get(i as usize).copied()
    }

    fn from_word(w: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.word() == w)
    }

    /// The mode a saved file names (`mode = open_mic`).
    pub fn parse_saved(text: &str) -> Option<Mode> {
        Saved::parse(text).mode
    }
}

/// What `voice-settings.txt` holds; a missing line keeps the current value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Saved {
    pub mode: Option<Mode>,
    pub level: Option<f32>,
    pub volume: Option<f32>,
    pub mic_volume: Option<f32>,
    pub input: Option<String>,
    pub output: Option<String>,
}

impl Saved {
    pub fn parse(text: &str) -> Saved {
        let mut s = Saved::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            let num = || v.parse::<f32>().ok().filter(|x| x.is_finite() && *x >= 0.0);
            match k {
                "mode" => s.mode = Mode::from_word(v),
                "open_mic_level" => s.level = num(),
                "volume" => s.volume = num(),
                "mic_volume" => s.mic_volume = num(),
                "input" => s.input = Some(v.to_owned()),
                "output" => s.output = Some(v.to_owned()),
                _ => {}
            }
        }
        s
    }

    /// The file for the settings in use now.
    fn now_text(mode: Mode) -> String {
        format!(
            "mode = {}\nopen_mic_level = {:.3}\nvolume = {:.2}\nmic_volume = {:.2}\ninput = {}\noutput = {}\n",
            mode.word(),
            tuning::open_mic_level(),
            tuning::output_volume(),
            tuning::mic_gain(),
            tuning::input_device(),
            tuning::output_device(),
        )
    }
}

const RANGES: [VoiceRange; 3] = [VoiceRange::Whisper, VoiceRange::Normal, VoiceRange::Shout];

fn range_index(r: VoiceRange) -> u32 {
    RANGES.iter().position(|x| *x == r).unwrap_or(1) as u32
}

fn steps(x: f32, step: f32) -> u32 {
    (x / step).round().max(0.0) as u32
}

/// The tunables the page shows (read from `americasm_voice::tuning`, or given in tests).
#[derive(Debug, Clone, PartialEq)]
pub struct Tunables {
    pub level: f32,
    pub volume: f32,
    pub mic_volume: f32,
    pub input: String,
    pub output: String,
}

impl Tunables {
    fn now() -> Self {
        Self {
            level: tuning::open_mic_level(),
            volume: tuning::output_volume(),
            mic_volume: tuning::mic_gain(),
            input: tuning::input_device(),
            output: tuning::output_device(),
        }
    }
}

/// Without the number Windows gives a second device of a kind ("2 — Arctis", "3 - 27G4").
fn unnumbered(s: &str) -> &str {
    let s = s.trim();
    let digits = s.trim_start_matches(|c: char| c.is_ascii_digit());
    match digits
        .trim_start()
        .strip_prefix(['-', '\u{2013}', '\u{2014}'])
    {
        Some(rest) if digits.len() < s.len() && !rest.trim().is_empty() => rest.trim(),
        _ => s,
    }
}

/// A device's name in its two parts: Windows calls a device "Microphone (HyperX QuadCast S)" (in
/// its own language): what is in the brackets names the device, what is before them its kind or
/// place ("27G4" for a screen's speakers).
fn parts(name: &str) -> (&str, &str) {
    match (name.find('('), name.rfind(')')) {
        (Some(a), Some(b)) if b > a + 1 => (unnumbered(&name[a + 1..b]), unnumbered(&name[..a])),
        _ => (unnumbered(name), ""),
    }
}

/// `s` by its start, cut to fit.
fn cut_end(s: &str) -> String {
    if s.chars().count() <= NAME_MAX {
        s.to_string()
    } else {
        let cut: String = s.chars().take(NAME_MAX - 1).collect();
        format!("{}\u{2026}", cut.trim_end())
    }
}

/// `s` by its end, cut to fit ("…Pro Wireless Chat").
fn cut_start(s: &str) -> String {
    let n = s.chars().count();
    if n <= NAME_MAX {
        return s.to_string();
    }
    let cut: String = s.chars().skip(n - (NAME_MAX - 1)).collect();
    // From a word's start when the cut is inside one.
    let cut = match cut.split_once(' ') {
        Some((_, rest)) if !rest.is_empty() => rest,
        _ => cut.as_str(),
    };
    format!("\u{2026}{cut}")
}

/// The devices' options: "Default" then the names (as many as fit), each short. Two devices named
/// alike show their kinds ("27G4", "27G4HRE"), names that start alike show their ends, and the
/// same name twice gets a number.
fn options(names: &[String], default: &str) -> Vec<String> {
    let names: Vec<&String> = names.iter().take(MAX_OPTIONS - 1).collect();
    let mut out = vec![default.to_string()];
    for (i, n) in names.iter().enumerate() {
        let (device, kind) = parts(n);
        let others = || {
            names
                .iter()
                .enumerate()
                .filter(move |(j, _)| *j != i)
                .map(|(_, o)| parts(o))
        };
        let base = if !kind.is_empty() && others().any(|(d, k)| d == device && k != kind) {
            cut_end(kind)
        } else if others().any(|(d, _)| d != device && cut_end(d) == cut_end(device)) {
            cut_start(device)
        } else {
            cut_end(device)
        };
        let mut s = base.clone();
        let mut k = 2;
        while out.contains(&s) {
            s = format!("{base} {k}");
            k += 1;
        }
        out.push(s);
    }
    out
}

/// The option of the device named `name` (0, "Default", when it is not listed).
fn index_of(names: &[String], name: &str) -> u32 {
    names
        .iter()
        .take(MAX_OPTIONS - 1)
        .position(|n| n == name)
        .map_or(0, |i| i as u32 + 1)
}

/// The page for these settings and devices.
pub fn page(
    s: &VoiceSettingsView,
    tun: &Tunables,
    inputs: &[String],
    outputs: &[String],
    t: &Words,
) -> Page {
    let row = |id: &str, kind: Kind, value: u32| Row {
        id: id.into(),
        label: t.get(&format!("voice.{id}")).into(),
        description: t.get(&format!("voice.{id}_about")).into(),
        kind,
        value,
    };
    let slider = Kind::Slider {
        min: 0,
        max: SLIDER_MAX,
    };
    Page {
        id: PAGE.into(),
        label: t.get("voice.tab").into(),
        on: None,
        sections: vec![
            Section {
                title: t.get("voice.chat").into(),
                rows: vec![
                    row(
                        "mode",
                        Kind::List(
                            Mode::ALL
                                .iter()
                                .map(|m| t.get(&format!("voice.mode.{}", m.word())).to_owned())
                                .collect(),
                        ),
                        Mode::of(s).index(),
                    ),
                    row(
                        "range",
                        Kind::List(
                            ["whisper", "normal", "shout"]
                                .iter()
                                .map(|r| t.get(&format!("voice.range.{r}")).to_owned())
                                .collect(),
                        ),
                        range_index(s.range),
                    ),
                    row(
                        "level",
                        Kind::Slider {
                            min: 1,
                            max: SLIDER_MAX,
                        },
                        steps(tun.level, LEVEL_STEP).clamp(1, SLIDER_MAX),
                    ),
                    row(
                        "volume",
                        slider.clone(),
                        steps(tun.volume, VOLUME_STEP).min(SLIDER_MAX),
                    ),
                    row(
                        "mic_volume",
                        slider,
                        steps(tun.mic_volume, MIC_STEP).min(SLIDER_MAX),
                    ),
                    row("test", Kind::Button, 0),
                ],
            },
            Section {
                title: t.get("voice.devices").into(),
                rows: vec![
                    row(
                        "input",
                        Kind::List(options(inputs, t.get("voice.default"))),
                        index_of(inputs, &tun.input),
                    ),
                    row(
                        "output",
                        Kind::List(options(outputs, t.get("voice.default"))),
                        index_of(outputs, &tun.output),
                    ),
                    row(
                        "meter",
                        Kind::Slider {
                            min: 0,
                            max: METER_MAX,
                        },
                        0,
                    ),
                ],
            },
        ],
    }
}

/// Uses a way of talking now.
fn apply_mode(m: Mode) {
    crate::runtime::set_voice_enabled(m != Mode::Off);
    crate::runtime::set_voice_open_mic(m == Mode::OpenMic);
}

/// Uses what a saved file holds.
fn apply_saved(s: &Saved) {
    if let Some(m) = s.mode {
        apply_mode(m);
    }
    if let Some(v) = s.level {
        tuning::set_open_mic_level(v);
    }
    if let Some(v) = s.volume {
        tuning::set_output_volume(v);
    }
    if let Some(v) = s.mic_volume {
        tuning::set_mic_gain(v);
    }
    if let Some(d) = &s.input {
        tuning::set_input_device(d);
    }
    if let Some(d) = &s.output {
        tuning::set_output_device(d);
    }
}

fn save(mode: Mode) {
    let Some(dir) = super::data_mp() else {
        return;
    };
    let path = dir.join(SAVED);
    let res = crate::sp_isolation::guard_mp_write_path_io(&path)
        .and_then(|p| std::fs::write(p, Saved::now_text(mode)));
    if let Err(e) = res {
        crate::diag_log::log("settings_tabs_voice", &format!("{SAVED} not saved: {e}"));
    }
}

/// Applies the player's change of `row` to `value`. False for a row that is not a setting.
fn apply(row: &str, value: u32, inputs: &[String], outputs: &[String]) -> bool {
    let device = |names: &[String]| {
        value
            .checked_sub(1)
            .and_then(|i| names.get(i as usize))
            .cloned()
            .unwrap_or_default()
    };
    match row {
        "mode" => match Mode::from_index(value) {
            Some(m) => apply_mode(m),
            None => return false,
        },
        "range" => match RANGES.get(value as usize) {
            Some(r) => {
                crate::runtime::set_voice_range(*r);
            }
            None => return false,
        },
        "level" => tuning::set_open_mic_level(value.max(1) as f32 * LEVEL_STEP),
        "volume" => tuning::set_output_volume(value as f32 * VOLUME_STEP),
        "mic_volume" => tuning::set_mic_gain(value as f32 * MIC_STEP),
        "input" => tuning::set_input_device(&device(inputs)),
        "output" => tuning::set_output_device(&device(outputs)),
        _ => return false,
    }
    true
}

/// Shows these settings and devices: the page (its lists may have changed) and every value, the
/// screen open or not.
fn publish(s: &VoiceSettingsView, tun: &Tunables, inputs: &[String], outputs: &[String], l: u32) {
    let p = page(s, tun, inputs, outputs, &words::for_language(l));
    let values: Vec<(String, u32)> = p
        .sections
        .iter()
        .flat_map(|sec| sec.rows.iter())
        .filter(|r| r.kind != Kind::Button && r.id != "meter")
        .map(|r| (r.id.clone(), r.value))
        .collect();
    super::retext(&p);
    pages::set_page(p);
    for (row, value) in values {
        super::update(PAGE, &row, value);
    }
}

/// Keeps the page and voice chat in step, for ever (its own thread): the player's changes are
/// used and saved, the meter follows the microphone, and changes from elsewhere (F8, a server's
/// voice resource, devices plugged in, the game's language) are shown.
pub fn run() {
    if let Some(text) = super::data_mp().and_then(|d| std::fs::read_to_string(d.join(SAVED)).ok()) {
        let saved = Saved::parse(&text);
        apply_saved(&saved);
        let mode = saved.mode.unwrap_or(Mode::PushToTalk);
        let now = Saved::now_text(mode).trim_end().replace('\n', "; ");
        crate::diag_log::log("settings_tabs_voice", &format!("saved: {now}"));
    }
    let (mut inputs, mut outputs) = americasm_voice::device_names();
    crate::diag_log::log(
        "settings_tabs_voice",
        &format!(
            "microphones: {} | speakers: {}",
            inputs.join(" / "),
            outputs.join(" / ")
        ),
    );
    let mut listed = std::time::Instant::now();
    let mut shown: Option<(VoiceSettingsView, Tunables, u32)> = None;
    let mut accepts = super::keys::accepts();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mut changed = false;
        for (_, row, value) in pages::changes(|p| p == PAGE) {
            super::trace("settings_tabs_voice", &format!("{row}={value}"));
            if apply(&row, value, &inputs, &outputs) {
                changed = true;
                crate::diag_log::log("settings_tabs_voice", &format!("{row}={value}"));
            }
        }
        let now = super::keys::accepts();
        if now != accepts && super::focused().is_some_and(|(p, r)| p == PAGE && r == "test") {
            let played = crate::runtime::play_voice_test_tone();
            crate::diag_log::log("settings_tabs_voice", &format!("test tone played={played}"));
        }
        accepts = now;
        let meter = (tuning::mic_level() * METER_MAX as f32 * METER_SCALE).round() as u32;
        super::update(PAGE, "meter", meter.min(METER_MAX));
        // Devices come and go: listed again now and then.
        let mut devices_changed = false;
        if listed.elapsed() > std::time::Duration::from_secs(5) {
            listed = std::time::Instant::now();
            let now = americasm_voice::device_names();
            if now != (inputs.clone(), outputs.clone()) {
                (inputs, outputs) = now;
                devices_changed = true;
            }
        }
        let Some(s) = crate::runtime::voice_settings() else {
            continue;
        };
        if changed {
            save(Mode::of(&s));
        }
        let tun = Tunables::now();
        let l = super::language();
        let want = Some((s, tun.clone(), l));
        if devices_changed || shown != want {
            publish(&s, &tun, &inputs, &outputs, l);
            shown = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn view(enabled: bool, open_mic: bool, range: VoiceRange) -> VoiceSettingsView {
        VoiceSettingsView {
            enabled,
            open_mic,
            range,
        }
    }

    fn tunables(input: &str) -> Tunables {
        Tunables {
            level: 0.012,
            volume: 1.0,
            mic_volume: 1.0,
            input: input.into(),
            output: String::new(),
        }
    }

    #[test]
    fn the_page_shows_the_settings() {
        let w = Words::new(HashMap::new());
        let names = vec!["Mic A".to_string(), "Mic B".to_string()];
        let p = page(
            &view(true, true, VoiceRange::Shout),
            &tunables("Mic B"),
            &names,
            &[],
            &w,
        );
        let rows: Vec<&Row> = p.sections.iter().flat_map(|s| &s.rows).collect();
        let v = |id: &str| rows.iter().find(|r| r.id == id).unwrap().value;
        assert_eq!((v("mode"), v("range")), (1, 2));
        assert_eq!((v("level"), v("volume"), v("mic_volume")), (2, 10, 5));
        assert_eq!((v("input"), v("output")), (2, 0));
        assert_eq!(p.label, "Voice");
        assert_eq!(p.sections[1].title, "Devices");
        assert_eq!(
            rows[0].kind,
            Kind::List(vec!["Push-to-talk".into(), "Open mic".into(), "Off".into()])
        );
        let input = rows.iter().find(|r| r.id == "input").unwrap();
        assert_eq!(
            input.kind,
            Kind::List(vec!["Default".into(), "Mic A".into(), "Mic B".into()])
        );
        let off = page(
            &view(false, true, VoiceRange::Whisper),
            &tunables(""),
            &[],
            &[],
            &w,
        );
        assert_eq!(off.sections[0].rows[0].value, 2);
        assert_eq!(off.sections[0].rows[1].value, 0);
    }

    #[test]
    fn every_row_has_words() {
        let w = Words::new(HashMap::new());
        let p = page(
            &view(true, false, VoiceRange::Normal),
            &tunables(""),
            &[],
            &[],
            &w,
        );
        for r in p.sections.iter().flat_map(|s| &s.rows) {
            assert!(!r.label.starts_with("voice."), "{}", r.id);
            assert!(!r.description.starts_with("voice."), "{}", r.id);
        }
    }

    #[test]
    fn the_saved_settings_are_read_back() {
        for m in Mode::ALL {
            assert_eq!(
                Mode::parse_saved(&format!("mode = {}\n", m.word())),
                Some(m)
            );
            assert_eq!(Mode::from_index(m.index()), Some(m));
        }
        assert_eq!(Mode::parse_saved("mode = loud"), None);
        assert_eq!(Mode::parse_saved(""), None);
        let s = Saved::parse(
            "mode = open_mic\nopen_mic_level = 0.020\nvolume = 1.50\nmic_volume = nan\ninput = Mikrofon (USB)\noutput =\n",
        );
        assert_eq!(s.mode, Some(Mode::OpenMic));
        assert_eq!(s.level, Some(0.02));
        assert_eq!(s.volume, Some(1.5));
        assert_eq!(s.mic_volume, None);
        assert_eq!(s.input.as_deref(), Some("Mikrofon (USB)"));
        assert_eq!(s.output.as_deref(), Some(""));
    }

    #[test]
    fn device_names_are_short() {
        let short = |n: &str| cut_end(parts(n).0);
        assert_eq!(short("Mikrofon (HyperX QuadCast S)"), "HyperX QuadCast S");
        assert_eq!(short("Głośniki (Realtek(R) Audio)"), "Realtek(R) Audio");
        assert_eq!(short("USB Audio"), "USB Audio");
        assert_eq!(
            short("Speakers (Very Long Device Name Of Some Kind)"),
            "Very Long Device Na\u{2026}"
        );
        assert_eq!(short("Speakers (2- USB Audio)"), "USB Audio");
        assert_eq!(short("Speakers (2 Ears)"), "2 Ears");
        let o = options(
            &["A (Same)".into(), "B (Same)".into(), "B (Same)".into()],
            "Default",
        );
        assert_eq!(o, vec!["Default", "A", "B", "B 2"]);
        // Names that start alike show their ends.
        let o = options(
            &[
                "Słuchawki (2 \u{2014} Arctis Pro Wireless Game)".into(),
                "Zestaw słuchawkowy (2 \u{2014} Arctis Pro Wireless Chat)".into(),
                "Mikrofon (HyperX QuadCast S)".into(),
            ],
            "Default",
        );
        assert_eq!(
            o,
            vec![
                "Default",
                "\u{2026}Pro Wireless Game",
                "\u{2026}Pro Wireless Chat",
                "HyperX QuadCast S"
            ]
        );
        // Two screens' speakers, the same device: named by the screens.
        let o = options(
            &[
                "3 - 27G4 (AMD High Definition Audio Device)".into(),
                "4 - 27G4HRE (AMD High Definition Audio Device)".into(),
            ],
            "Default",
        );
        assert_eq!(o, vec!["Default", "27G4", "27G4HRE"]);
    }

    #[test]
    fn a_long_device_list_is_cut_to_what_a_list_holds() {
        let names: Vec<String> = (0..30).map(|i| format!("d{i}")).collect();
        assert_eq!(options(&names, "Default").len(), MAX_OPTIONS);
        assert_eq!(index_of(&names, "d20"), 0, "not listed: default");
    }
}
