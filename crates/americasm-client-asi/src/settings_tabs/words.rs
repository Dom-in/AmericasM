//! The words our settings tabs show: built in for twelve languages (`languages/<code>.txt`, the
//! translations of AmericanM's settings pages), and the player's own files over them.
//!
//! `<data-mp>\languages\<code>.txt` (for example `pl.txt`, `de.txt`) holds `key = text` lines;
//! `#` starts a comment. It is used while the game shows its text in that language (the game's
//! language id is the joaat hash of the code), over the built-in words of that language, which
//! are over the English ones.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The English words, under every language.
const ENGLISH: &str = include_str!("languages/en.txt");

/// The built-in languages: the codes the game may name each by, and its words.
const BUILT_IN: &[(&[&str], &str)] = &[
    (&["en", "en-us", "en-gb"], ENGLISH),
    (&["pl", "pl-pl"], include_str!("languages/pl.txt")),
    (&["de", "de-de"], include_str!("languages/de.txt")),
    (&["fr", "fr-fr"], include_str!("languages/fr.txt")),
    (&["it", "it-it"], include_str!("languages/it.txt")),
    (
        &["es", "es-es", "es-mx", "es-419"],
        include_str!("languages/es.txt"),
    ),
    (&["pt", "pt-br", "pt-pt"], include_str!("languages/pt.txt")),
    (&["ru", "ru-ru"], include_str!("languages/ru.txt")),
    (&["ja", "ja-jp"], include_str!("languages/ja.txt")),
    (&["ko", "ko-kr"], include_str!("languages/ko.txt")),
    (
        &["zh", "zh-cn", "zh-hans", "zh-chs"],
        include_str!("languages/zh-hans.txt"),
    ),
    (
        &["zh-tw", "zh-hk", "zh-hant", "zh-cht"],
        include_str!("languages/zh-hant.txt"),
    ),
];

/// The built-in words of the language the game names `id` (none: English alone).
fn built_in(id: u32) -> HashMap<String, String> {
    BUILT_IN
        .iter()
        .find(|(codes, _)| {
            codes
                .iter()
                .any(|c| crate::metaped_wardrobe::joaat(c) == id)
        })
        .map(|(_, text)| parse(text))
        .unwrap_or_default()
}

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
        let mut texts = parse(ENGLISH);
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
    let mut words = built_in(id);
    words.extend(over);
    let w = Arc::new(Words::new(words));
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
        let lines: Vec<(&str, &str)> = ENGLISH
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once(" = "))
            .collect();
        let mut keys: Vec<&str> = lines.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
        for (k, v) in lines {
            if !k.ends_with("_about") {
                assert!(v.chars().count() <= 30, "{k}: {v}");
            }
        }
    }

    #[test]
    fn every_built_in_language_has_every_english_word() {
        let en = parse(ENGLISH);
        for (codes, text) in BUILT_IN {
            let words = parse(text);
            for k in en.keys() {
                assert!(words.contains_key(k), "{}: {k}", codes[0]);
            }
            let placeholder = words
                .get("binds.server_about")
                .is_some_and(|t| t.contains("{command}"));
            assert!(placeholder, "{}: {{command}}", codes[0]);
        }
    }

    #[test]
    fn the_games_language_brings_its_built_in_words() {
        let pl = built_in(crate::metaped_wardrobe::joaat("pl"));
        let w = Words::new(pl);
        assert_eq!(w.get("voice.tab"), "Głos");
        assert_eq!(w.get("voice.range.shout"), "Krzyk");
        assert!(built_in(0).is_empty());
    }

    #[test]
    fn the_games_language_picks_the_file_by_its_code() {
        // The game names its languages by the joaat hash of the code: Polish is 0x0ffe1db5.
        assert_eq!(crate::metaped_wardrobe::joaat("pl"), 0x0ffe_1db5);
    }
}
