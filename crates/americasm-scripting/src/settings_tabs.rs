//! Settings tabs that client resources add to the game's own settings screen
//! (`AddSettingsTab`): a tab of sections, each a list of switches, lists, sliders and buttons.
//!
//! A script describes a tab; the client shows it as a tab of the game's settings screen and
//! tells the script what the player changed with the client event [`CHANGED_EVENT`]
//! (`tab, row, value`, sent to the owning resource only). The player's picks are saved per
//! server ([`SavedValues`]) and come back as the same event the next time the tab is added.
//! Nothing here touches the game.

use std::collections::BTreeMap;

use crate::ScriptValue;

/// The client event a resource hears when the player changes one of its rows.
pub const CHANGED_EVENT: &str = "americasm:settingChanged";

/// Tabs one resource may have.
pub const TABS_MAX: usize = 4;
/// Sections in one tab.
pub const SECTIONS_MAX: usize = 8;
/// Rows in one section.
pub const ROWS_MAX: usize = 32;
/// A list's options (the settings screen's own limit).
pub const OPTIONS_MAX: usize = 16;
/// The longest tab or row id.
pub const ID_MAX: usize = 32;
/// The most characters a label shows (more wraps the row).
pub const LABEL_MAX: usize = 40;
pub const DESCRIPTION_MAX: usize = 300;
/// The top of a slider.
pub const SLIDER_MAX: u32 = 1000;

/// What a row is, and what its value means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// Off (0) or on (1), with the words shown for each ("Off" / "On" when none).
    Switch {
        off: Option<String>,
        on: Option<String>,
    },
    /// One of named options; the value is the index (from 0).
    List(Vec<String>),
    /// A whole number from `min` to `max`.
    Slider { min: u32, max: u32 },
    /// Only its label: the player picks it.
    Button,
}

impl RowKind {
    /// The values a row of this kind can hold.
    pub fn range(&self) -> (u32, u32) {
        match self {
            RowKind::Switch { .. } => (0, 1),
            RowKind::List(o) => (0, o.len().saturating_sub(1) as u32),
            RowKind::Slider { min, max } => (*min, *max),
            RowKind::Button => (0, 0),
        }
    }

    /// Whether a row of this kind can hold `v` (a button holds nothing).
    pub fn holds(&self, v: u32) -> bool {
        let (lo, hi) = self.range();
        !matches!(self, RowKind::Button) && (lo..=hi).contains(&v)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabRow {
    /// Unique in its tab.
    pub id: String,
    pub label: String,
    pub description: String,
    pub kind: RowKind,
    pub value: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSection {
    pub title: String,
    pub rows: Vec<TabRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    /// Unique among the resource's tabs.
    pub id: String,
    pub label: String,
    pub sections: Vec<TabSection>,
}

impl Tab {
    pub fn row(&self, id: &str) -> Option<&TabRow> {
        self.sections
            .iter()
            .flat_map(|s| &s.rows)
            .find(|r| r.id == id)
    }

    fn row_mut(&mut self, id: &str) -> Option<&mut TabRow> {
        self.sections
            .iter_mut()
            .flat_map(|s| &mut s.rows)
            .find(|r| r.id == id)
    }

    /// Sets a row's value; `true` when it changed (an unknown row, a button or a value the row
    /// cannot hold changes nothing).
    pub fn set(&mut self, row: &str, value: u32) -> bool {
        match self.row_mut(row) {
            Some(r) if r.kind.holds(value) && r.value != value => {
                r.value = value;
                true
            }
            _ => false,
        }
    }
}

/// What a resource does with its tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabOp {
    /// `AddSettingsTab`: a new tab, or one in place of the tab with its id.
    Set(Tab),
    /// `RemoveSettingsTab`.
    Remove { tab: String },
    /// `SetSettingsValue`: the resource's own change of a row's value.
    Value {
        tab: String,
        row: String,
        value: u32,
    },
}

/// A tab's or row's id: 1-32 of `A-Z a-z 0-9 _ -`.
pub fn check_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{id:?}: ids are 1-{ID_MAX} letters, digits, _ or -"
        ))
    }
}

/// `s` on one line, cut to `max` characters.
pub fn one_line(s: &str, max: usize) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// A row's value as scripts see it: a switch's boolean, a list's option number (from 1), a
/// slider's number; `true` for a picked button (`None`).
pub fn value_to_script(kind: &RowKind, v: Option<u32>) -> ScriptValue {
    match (kind, v) {
        (RowKind::Switch { .. }, Some(v)) => ScriptValue::Bool(v != 0),
        (RowKind::List(_), Some(v)) => ScriptValue::Int(i64::from(v) + 1),
        (RowKind::Slider { .. }, Some(v)) => ScriptValue::Int(i64::from(v)),
        (RowKind::Button, _) => ScriptValue::Bool(true),
        (_, None) => ScriptValue::Null,
    }
}

/// The values the player picked on one server's tabs, by (resource, tab, row). Saved as text:
/// a line per value, `resource<TAB>tab<TAB>row<TAB>value`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SavedValues {
    values: BTreeMap<(String, String, String), u32>,
    dirty: bool,
}

impl SavedValues {
    /// Reads saved values; lines that are not values are left out.
    pub fn parse(text: &str) -> Self {
        let mut values = BTreeMap::new();
        for line in text.lines() {
            let mut f = line.split('\t');
            let (Some(r), Some(t), Some(row), Some(v), None) =
                (f.next(), f.next(), f.next(), f.next(), f.next())
            else {
                continue;
            };
            if r.is_empty() || check_id(t).is_err() || check_id(row).is_err() {
                continue;
            }
            if let Ok(v) = v.trim().parse::<u32>() {
                values.insert((r.to_owned(), t.to_owned(), row.to_owned()), v);
            }
        }
        Self {
            values,
            dirty: false,
        }
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for ((r, t, row), v) in &self.values {
            out.push_str(&format!("{r}\t{t}\t{row}\t{v}\n"));
        }
        out
    }

    pub fn get(&self, resource: &str, tab: &str, row: &str) -> Option<u32> {
        self.values
            .get(&(resource.to_owned(), tab.to_owned(), row.to_owned()))
            .copied()
    }

    pub fn set(&mut self, resource: &str, tab: &str, row: &str, value: u32) {
        // A name that would break its line is not saved.
        if resource.is_empty() || resource.contains(['\t', '\n', '\r']) {
            return;
        }
        let key = (resource.to_owned(), tab.to_owned(), row.to_owned());
        if self.values.insert(key, value) != Some(value) {
            self.dirty = true;
        }
    }

    /// Whether values changed since the last call (they are to be saved).
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_values_round_trip_and_skip_bad_lines() {
        let mut s = SavedValues::parse("hud\tmain\tspeed\t1\nbad line\nhud\tmain\tsize\tx\n");
        assert_eq!(s.get("hud", "main", "speed"), Some(1));
        assert_eq!(s.get("hud", "main", "size"), None);
        assert!(!s.take_dirty());
        s.set("hud", "main", "speed", 1);
        assert!(!s.take_dirty(), "the same value is no change");
        s.set("hud", "main", "size", 7);
        s.set("bad\tname", "main", "size", 7);
        assert!(s.take_dirty());
        assert!(!s.take_dirty());
        let again = SavedValues::parse(&s.to_text());
        assert_eq!(again.get("hud", "main", "size"), Some(7));
        assert_eq!(again.to_text(), s.to_text());
    }

    #[test]
    fn ids_are_short_and_plain() {
        assert!(check_id("hud_main-2").is_ok());
        for bad in ["", "a b", "a:b", "a\tb", &"x".repeat(ID_MAX + 1)] {
            assert!(check_id(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_tab_keeps_values_it_can_hold() {
        let row = |id: &str, kind: RowKind, value: u32| TabRow {
            id: id.into(),
            label: id.into(),
            description: String::new(),
            kind,
            value,
        };
        let mut t = Tab {
            id: "t".into(),
            label: "T".into(),
            sections: vec![TabSection {
                title: String::new(),
                rows: vec![
                    row("s", RowKind::Slider { min: 2, max: 4 }, 2),
                    row("b", RowKind::Button, 0),
                ],
            }],
        };
        assert!(t.set("s", 4));
        assert!(!t.set("s", 4));
        assert!(!t.set("s", 5));
        assert!(!t.set("s", 1));
        assert!(!t.set("b", 0));
        assert!(!t.set("nope", 3));
        assert_eq!(t.row("s").unwrap().value, 4);
    }

    #[test]
    fn values_reach_scripts_in_their_own_terms() {
        let list = RowKind::List(vec!["a".into(), "b".into()]);
        assert_eq!(value_to_script(&list, Some(1)), ScriptValue::Int(2));
        let sw = RowKind::Switch {
            off: None,
            on: None,
        };
        assert_eq!(value_to_script(&sw, Some(0)), ScriptValue::Bool(false));
        assert_eq!(
            value_to_script(&RowKind::Button, None),
            ScriptValue::Bool(true)
        );
        assert_eq!(
            value_to_script(&RowKind::Slider { min: 0, max: 9 }, Some(7)),
            ScriptValue::Int(7)
        );
    }
}
