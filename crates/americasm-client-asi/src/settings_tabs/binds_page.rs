//! The Key Binds tab: the key binds registry (`keybinds.json`: the built-in actions and the
//! resources' `RegisterKeyMapping`) on the game's settings screen, a row per action naming its
//! key ("Push-to-talk: N"), a section for the built-in actions and one per resource.
//!
//! Enter on a row, then a key, binds that key (Esc keeps the key); the bind is saved and used at
//! once, as `F8 bind <action> <key>` does. A key the registry refuses (reserved, or bound to
//! another action) leaves the bind as it was, with a log line.

use super::keys::{self, Captured};
use super::pages::{self, Kind, Page, Row, Section};
use super::words::{self, Words};
use crate::keybinds::KeyMapping;

pub const PAGE: &str = "binds";
/// The resource of the built-in actions.
const CORE: &str = "core";

/// The binds page: the built-in actions, then a section per resource (in name order).
pub fn page(binds: &[KeyMapping], w: &Words) -> Page {
    let mut resources: Vec<&str> = binds.iter().map(|b| b.resource.as_str()).collect();
    resources.sort_unstable_by_key(|r| (*r != CORE, *r));
    resources.dedup();
    let sections = resources
        .into_iter()
        .map(|res| Section {
            title: if res == CORE {
                w.get("binds.section.core").to_owned()
            } else {
                res.to_owned()
            },
            rows: binds
                .iter()
                .filter(|b| b.resource == res)
                .map(|b| Row {
                    id: b.action.clone(),
                    label: if b.description.trim().is_empty() {
                        b.action.clone()
                    } else {
                        b.description.clone()
                    },
                    description: if res == CORE {
                        w.get("binds.row_about").to_owned()
                    } else {
                        w.get("binds.server_about").replace("{command}", &b.action)
                    },
                    kind: Kind::Text(b.bound_key.clone()),
                    value: 0,
                })
                .collect(),
        })
        .collect();
    Page {
        id: PAGE.into(),
        label: w.get("binds.tab").into(),
        on: None,
        sections,
    }
}

/// The text on the right of each row of `p`.
fn texts(p: &Page) -> Vec<(String, String)> {
    p.sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter_map(|r| match &r.kind {
            Kind::Text(t) => Some((r.id.clone(), t.clone())),
            _ => None,
        })
        .collect()
}

/// The page's rows and words without the keys: when these change, the page is built again; keys
/// alone change in place.
fn shape(p: &Page) -> Vec<String> {
    let mut v = vec![p.label.clone()];
    for s in &p.sections {
        v.push(s.title.clone());
        for r in &s.rows {
            v.extend([r.id.clone(), r.label.clone(), r.description.clone()]);
        }
    }
    v
}

/// Binds the virtual key `vk` to `action`.
fn bind(action: &str, vk: u32) {
    let Some(name) = crate::keybinds::key_name_for_vk(vk) else {
        return;
    };
    match crate::runtime::rebind_key(action, &name) {
        Ok(m) => crate::diag_log::log(
            "settings_tabs_binds",
            &format!("{} = {}", m.action, m.bound_key),
        ),
        Err(e) => crate::diag_log::log(
            "settings_tabs_binds",
            &format!("{action} not bound to {name}: {e}"),
        ),
    }
}

/// Keeps the binds rows, for ever (its own thread): shows the keys, and binds a key when the
/// player picks a row and presses one.
pub fn run() {
    let mut waiting: Option<String> = None;
    let mut built: Option<Vec<String>> = None;
    let mut shown: Vec<(String, String)> = Vec::new();
    let mut accepts = keys::accepts();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let now = keys::accepts();
        let picked = now != accepts;
        accepts = now;
        let on = super::focused().filter(|(p, _)| p == PAGE).map(|(_, r)| r);
        match &waiting {
            None => {
                if picked && let Some(a) = on {
                    super::trace("settings_tabs_binds", &format!("waiting for a key: {a}"));
                    keys::capture_start();
                    waiting = Some(a);
                }
            }
            Some(a) => {
                if let Some(got) = keys::capture_take() {
                    if let Captured::Key(vk) = got {
                        bind(a, vk);
                    }
                    waiting = None;
                } else if on.as_deref() != Some(a.as_str()) {
                    // Left the row or the screen: nothing bound.
                    keys::capture_stop();
                    waiting = None;
                }
            }
        }
        let Some(binds) = crate::runtime::keybind_list() else {
            continue;
        };
        let w = words::for_language(super::language());
        let p = page(&binds, &w);
        let mut want = texts(&p);
        if let Some(a) = &waiting {
            for (id, t) in &mut want {
                if id == a {
                    *t = w.get("binds.press").into();
                }
            }
        }
        let s = shape(&p);
        if built.as_ref() != Some(&s) {
            super::retext(&p);
            pages::set_page(p);
            if built.is_some() {
                crate::diag_log::log(
                    "settings_tabs_binds",
                    "rows changed: shown the next time the tab opens",
                );
            }
            built = Some(s);
            shown.clone_from(&want);
        }
        for (id, t) in &want {
            if !shown.iter().any(|(i, s)| i == id && s == t) {
                super::show_text(PAGE, id, t);
            }
        }
        shown = want;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keybinds::KeybindRegistry;
    use std::collections::HashMap;

    #[test]
    fn the_built_in_actions_come_first_then_each_resource() {
        let mut reg = KeybindRegistry::new();
        reg.register_key_mapping("police", "open_mdt", "Open police MDT", "F7")
            .unwrap();
        reg.register_key_mapping("emotes", "handsup", "", "X")
            .unwrap();
        let p = page(&reg.list(), &Words::new(HashMap::new()));
        let titles: Vec<&str> = p.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["AmericasM", "emotes", "police"]);
        assert_eq!(p.label, "Key Binds");
        let row = |id: &str| {
            p.sections
                .iter()
                .flat_map(|s| &s.rows)
                .find(|r| r.id == id)
                .unwrap()
        };
        assert_eq!(row("voice_ptt").kind, Kind::Text("N".into()));
        assert_eq!(row("voice_ptt").label, "Proximity Voice Push-to-Talk");
        assert_eq!(row("open_mdt").kind, Kind::Text("F7".into()));
        assert!(row("open_mdt").description.contains("open_mdt"));
        // No description: the action names the row.
        assert_eq!(row("handsup").label, "handsup");
    }

    #[test]
    fn a_new_key_changes_the_row_in_place() {
        let mut reg = KeybindRegistry::new();
        let w = Words::new(HashMap::new());
        let a = page(&reg.list(), &w);
        reg.rebind("voice_ptt", "V").unwrap();
        let b = page(&reg.list(), &w);
        assert_eq!(shape(&a), shape(&b));
        assert_ne!(texts(&a), texts(&b));
        reg.register_key_mapping("jobs", "jobmenu", "Job menu", "F9")
            .unwrap();
        assert_ne!(shape(&b), shape(&page(&reg.list(), &w)));
    }
}
