//! The words our settings tabs show, in English, and in other languages from the player's own
//! files.
//!
//! `<data-mp>\languages\<code>.txt` (for example `pl.txt`, `de.txt`) holds `key = text` lines
//! over the English words; `#` starts a comment. It is used while the game shows its text in
//! that language (the game's language id is the joaat hash of the code).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The English words.
const ENGLISH: &[(&str, &str)] = &[
    ("voice.tab", "Voice"),
    ("voice.chat", "Voice chat"),
    ("voice.mode", "Talk with"),
    (
        "voice.mode_about",
        "Push-to-talk sends your voice while you hold its key (Key Binds tab). Open mic sends it whenever you speak. Off turns voice chat off.",
    ),
    ("voice.mode.push_to_talk", "Push-to-talk"),
    ("voice.mode.open_mic", "Open mic"),
    ("voice.mode.off", "Off"),
    ("voice.range", "Range"),
    (
        "voice.range_about",
        "How far your voice carries. A server can change it.",
    ),
    ("voice.range.whisper", "Whisper"),
    ("voice.range.normal", "Normal"),
    ("voice.range.shout", "Shout"),
    ("voice.test", "Test sound"),
    (
        "voice.test_about",
        "Plays a short tone in your headphones or speakers.",
    ),
    ("binds.tab", "Key Binds"),
    ("binds.section.core", "AmericasM"),
    (
        "binds.row_about",
        "Press Enter, then the new key. Esc keeps the key.",
    ),
    (
        "binds.server_about",
        "The server's command {command}. Press Enter, then the new key. Esc keeps the key.",
    ),
    ("binds.press", "Press a key"),
    ("tabs.off", "Off"),
    ("tabs.on", "On"),
];

/// `key = text` lines; anything else is left out.
pub fn parse(text: &str) -> HashMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            let (k, v) = (k.trim(), v.trim());
            (!k.is_empty() && !v.is_empty()).then(|| (k.to_owned(), v.to_owned()))
        })
        .collect()
}

/// The words in one language, English where it has none.
pub struct Words {
    texts: HashMap<String, String>,
}

impl Words {
    /// English, with `over` over it.
    pub fn new(over: HashMap<String, String>) -> Self {
        let mut texts: HashMap<String, String> = ENGLISH
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        texts.extend(over);
        Self { texts }
    }

    /// The text for `key` (the key itself when there is none).
    pub fn get<'a>(&'a self, key: &'a str) -> &'a str {
        self.texts.get(key).map_or(key, String::as_str)
    }
}

/// Where the player's language files are (`<data-mp>\languages`), set at install.
static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static CACHE: Mutex<Vec<(u32, Arc<Words>)>> = Mutex::new(Vec::new());

/// Sets the folder of the player's language files.
pub fn set_dir(dir: PathBuf) {
    *DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The words for the game's language `id` (the joaat of its code, 0 while unknown): read once
/// per language.
pub fn for_language(id: u32) -> Arc<Words> {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, w)) = cache.iter().find(|(i, _)| *i == id) {
        return w.clone();
    }
    let dir = DIR.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let over = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt"))
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|code| crate::metaped_wardrobe::joaat(code) == id)
        })
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse(&t))
        .unwrap_or_default();
    let w = Arc::new(Words::new(over));
    cache.push((id, w.clone()));
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_players_file_changes_words_and_english_fills_in() {
        let w = Words::new(parse(
            "# Polish\nvoice.tab = Głos\nbroken line\nbinds.tab=Klawisze\n = x\n",
        ));
        assert_eq!(w.get("voice.tab"), "Głos");
        assert_eq!(w.get("binds.tab"), "Klawisze");
        assert_eq!(w.get("voice.chat"), "Voice chat");
        assert_eq!(w.get("no.such"), "no.such");
    }

    #[test]
    fn english_has_every_word_once_and_labels_fit() {
        let mut keys: Vec<&str> = ENGLISH.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
        for (k, v) in ENGLISH {
            if !k.ends_with("_about") {
                assert!(v.chars().count() <= 30, "{k}: {v}");
            }
        }
    }

    #[test]
    fn the_games_language_picks_the_file_by_its_code() {
        // The game names its languages by the joaat hash of the code: Polish is 0x0ffe1db5.
        assert_eq!(crate::metaped_wardrobe::joaat("pl"), 0x0ffe_1db5);
    }
}
