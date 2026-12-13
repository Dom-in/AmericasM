//! The Voice tab: voice chat's settings on the game's settings screen.
//!
//! How the player talks (push-to-talk, open mic, or voice off), how far the voice carries
//! (whisper, normal, shout; a server's voice resource can change it) and a test sound. A change
//! is used at once; the way of talking is saved to `<data-mp>\voice-settings.txt`. The
//! push-to-talk key is on the Key Binds tab.

use americasm_proto::VoiceRange;

use super::pages::{self, Kind, Page, Row, Section};
use super::words::{self, Words};
use crate::runtime::VoiceSettingsView;

pub const PAGE: &str = "voice";
/// The saved way of talking.
const SAVED: &str = "voice-settings.txt";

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

    /// The mode a saved file names (`mode = open_mic`).
    pub fn parse_saved(text: &str) -> Option<Mode> {
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "mode")
                .then(|| Mode::ALL.into_iter().find(|m| m.word() == v.trim()))
                .flatten()
        })
    }
}

const RANGES: [VoiceRange; 3] = [VoiceRange::Whisper, VoiceRange::Normal, VoiceRange::Shout];

fn range_index(r: VoiceRange) -> u32 {
    RANGES.iter().position(|x| *x == r).unwrap_or(1) as u32
}

/// The page for these settings.
pub fn page(s: &VoiceSettingsView, t: &Words) -> Page {
    let row = |id: &str, kind: Kind, value: u32| Row {
        id: id.into(),
        label: t.get(&format!("voice.{id}")).into(),
        description: t.get(&format!("voice.{id}_about")).into(),
        kind,
        value,
    };
    Page {
        id: PAGE.into(),
        label: t.get("voice.tab").into(),
        on: None,
        sections: vec![Section {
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
                row("test", Kind::Button, 0),
            ],
        }],
    }
}

/// Uses a way of talking now.
fn apply_mode(m: Mode) {
    crate::runtime::set_voice_enabled(m != Mode::Off);
    crate::runtime::set_voice_open_mic(m == Mode::OpenMic);
}

fn save_mode(m: Mode) {
    let Some(dir) = super::data_mp() else {
        return;
    };
    let path = dir.join(SAVED);
    let res = crate::sp_isolation::guard_mp_write_path_io(&path)
        .and_then(|p| std::fs::write(p, format!("mode = {}\n", m.word())));
    if let Err(e) = res {
        crate::diag_log::log("settings_tabs_voice", &format!("{SAVED} not saved: {e}"));
    }
}

/// Shows these settings: the page and every value, the screen open or not.
fn publish(s: &VoiceSettingsView, language: u32) {
    let p = page(s, &words::for_language(language));
    let values: Vec<(String, u32)> = p
        .sections
        .iter()
        .flat_map(|sec| sec.rows.iter())
        .filter(|r| r.kind != Kind::Button)
        .map(|r| (r.id.clone(), r.value))
        .collect();
    super::retext(&p);
    pages::set_page(p);
    for (row, value) in values {
        super::update(PAGE, &row, value);
    }
}

/// Keeps the page and voice chat in step, for ever (its own thread): the player's changes are
/// used, and changes from elsewhere (F8, a server's voice resource, the game's language) are
/// shown.
pub fn run() {
    let saved = super::data_mp()
        .and_then(|d| std::fs::read_to_string(d.join(SAVED)).ok())
        .and_then(|t| Mode::parse_saved(&t));
    if let Some(m) = saved {
        apply_mode(m);
        crate::diag_log::log("settings_tabs_voice", &format!("saved mode={}", m.word()));
    }
    let mut shown: Option<(VoiceSettingsView, u32)> = None;
    let mut accepts = super::keys::accepts();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        for (_, row, value) in pages::changes(|p| p == PAGE) {
            super::trace("settings_tabs_voice", &format!("{row}={value}"));
            match row.as_str() {
                "mode" => {
                    if let Some(m) = Mode::from_index(value) {
                        apply_mode(m);
                        save_mode(m);
                        crate::diag_log::log("settings_tabs_voice", &format!("mode={}", m.word()));
                    }
                }
                "range" => {
                    if let Some(r) = RANGES.get(value as usize) {
                        crate::runtime::set_voice_range(*r);
                        crate::diag_log::log("settings_tabs_voice", &format!("range={r:?}"));
                    }
                }
                _ => {}
            }
        }
        let now = super::keys::accepts();
        if now != accepts && super::focused().is_some_and(|(p, r)| p == PAGE && r == "test") {
            let played = crate::runtime::play_voice_test_tone();
            crate::diag_log::log("settings_tabs_voice", &format!("test tone played={played}"));
        }
        accepts = now;
        let Some(s) = crate::runtime::voice_settings() else {
            continue;
        };
        let l = super::language();
        if shown != Some((s, l)) {
            publish(&s, l);
            shown = Some((s, l));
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

    #[test]
    fn the_page_shows_the_settings() {
        let w = Words::new(HashMap::new());
        let p = page(&view(true, true, VoiceRange::Shout), &w);
        let rows: Vec<&Row> = p.sections.iter().flat_map(|s| &s.rows).collect();
        let v = |id: &str| rows.iter().find(|r| r.id == id).unwrap().value;
        assert_eq!((v("mode"), v("range")), (1, 2));
        assert_eq!(p.label, "Voice");
        assert_eq!(
            rows[0].kind,
            Kind::List(vec!["Push-to-talk".into(), "Open mic".into(), "Off".into()])
        );
        assert_eq!(rows[2].kind, Kind::Button);
        let off = page(&view(false, true, VoiceRange::Whisper), &w);
        assert_eq!(off.sections[0].rows[0].value, 2);
        assert_eq!(off.sections[0].rows[1].value, 0);
    }

    #[test]
    fn the_saved_mode_is_read_back() {
        for m in Mode::ALL {
            assert_eq!(
                Mode::parse_saved(&format!("mode = {}\n", m.word())),
                Some(m)
            );
            assert_eq!(Mode::from_index(m.index()), Some(m));
        }
        assert_eq!(Mode::parse_saved("mode = loud"), None);
        assert_eq!(Mode::parse_saved(""), None);
    }
}
