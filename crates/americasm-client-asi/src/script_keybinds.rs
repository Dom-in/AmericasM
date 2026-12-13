//! Fires client resource commands bound with `RegisterKeyMapping`.
//!
//! A mapping such as `RegisterKeyMapping("+handsup", "Hands up", "keyboard", "X")` registers the
//! action `handsup` in the persistent [`KeybindRegistry`] (so players can rebind it with `binds`),
//! then [`ScriptKeyDispatcher::poll`] turns key edges into command lines:
//!
//! - plain command `emotes`: pressing the key runs `emotes`;
//! - `+command`: pressing runs `+command`, releasing runs `-command` (FiveM hold semantics).
//!
//! While gameplay input is suppressed (chat, F8, a focused NUI page, pause) no new presses fire,
//! and every held `+command` is released so nothing stays stuck down.

use americasm_scripting::ScriptKeyMapping;

use crate::keybinds::{KeybindRegistry, normalize_action_name};

/// Maximum script key bindings tracked at once (the registry caps total entries too).
pub const MAX_SCRIPT_KEY_BINDINGS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Binding {
    action: String,
    command: String,
    vk: u32,
    down: bool,
}

/// Edge-triggered dispatcher for `RegisterKeyMapping` commands.
#[derive(Debug, Default)]
pub struct ScriptKeyDispatcher {
    bindings: Vec<Binding>,
    last_mappings: Vec<ScriptKeyMapping>,
}

/// Returns the keybind action id for a mapped command (`+handsup` -> `handsup`).
pub fn action_for_command(command: &str) -> Option<String> {
    let trimmed = command.trim();
    let bare = trimmed
        .strip_prefix('+')
        .or_else(|| trimmed.strip_prefix('-'))
        .unwrap_or(trimmed);
    normalize_action_name(bare).ok()
}

fn is_keyboard_mapper(mapper: &str) -> bool {
    let m = mapper.trim();
    m.is_empty() || m.eq_ignore_ascii_case("keyboard")
}

impl ScriptKeyDispatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of active bindings (for diagnostics and tests).
    pub fn binding_count(&self) -> usize {
        self.bindings.len()
    }

    /// Re-reads the resource mappings when they changed. Registers each keyboard mapping in the
    /// registry (keeping a player's saved rebind) and refreshes the bound virtual-key codes.
    /// Returns `true` when the binding set changed.
    pub fn sync(&mut self, mappings: &[ScriptKeyMapping], registry: &mut KeybindRegistry) -> bool {
        if mappings == self.last_mappings.as_slice() {
            // Rebinds happen through the registry; pick up new VKs without a full rebuild.
            for b in &mut self.bindings {
                if let Some(vk) = registry.vk_for_action(&b.action)
                    && vk != b.vk
                {
                    b.vk = vk;
                    b.down = false;
                }
            }
            return false;
        }
        self.last_mappings = mappings.to_vec();
        let mut next: Vec<Binding> = Vec::new();
        for m in mappings {
            if next.len() >= MAX_SCRIPT_KEY_BINDINGS || !is_keyboard_mapper(&m.mapper) {
                continue;
            }
            let command = m.command.trim();
            if command.starts_with('-') {
                continue;
            }
            let Some(action) = action_for_command(command) else {
                continue;
            };
            if registry
                .register_key_mapping(&m.resource, &action, &m.description, &m.key)
                .is_err()
            {
                continue;
            }
            let Some(vk) = registry.vk_for_action(&action) else {
                continue;
            };
            if next.iter().any(|b| b.action == action) {
                continue;
            }
            let down = self
                .bindings
                .iter()
                .find(|b| b.action == action && b.vk == vk)
                .is_some_and(|b| b.down);
            next.push(Binding {
                action,
                command: command.to_owned(),
                vk,
                down,
            });
        }
        self.bindings = next;
        true
    }

    /// Samples every bound key with `is_down(vk)` and returns the command lines to run, in order.
    ///
    /// When `suppressed` is `true`, blocks new presses and forces held `+command` bindings to
    /// release immediately (e.g. pause menu, chat, or `F8` console).
    pub fn poll(&mut self, is_down: impl Fn(u32) -> bool, suppressed: bool) -> Vec<String> {
        self.poll_with_hold_policy(is_down, suppressed, suppressed)
    }

    /// Samples every bound key with separate policies for blocking new presses vs forcing held
    /// `+command` bindings to release.
    ///
    /// When a hold-to-open NUI surface (such as `+weaponwheel` on `Tab` or `+emotewheel` on `F5`)
    /// takes NUI focus, `suppress_new_presses` is `true` while `force_release_holds` stays `false`
    /// so other keybinds cannot fire yet the held trigger key keeps tracking until physical release
    /// (preventing a synthetic 1-frame `-weaponwheel` release while `Tab` is still held).
    /// Pause, chat, `F8` console, and photo mode set `force_release_holds = true` so nothing stays
    /// stuck down.
    pub fn poll_with_hold_policy(
        &mut self,
        is_down: impl Fn(u32) -> bool,
        suppress_new_presses: bool,
        force_release_holds: bool,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for b in &mut self.bindings {
            let physical_down = is_down(b.vk);
            let now_down = if b.down {
                !force_release_holds && physical_down
            } else {
                !suppress_new_presses && physical_down
            };
            if now_down && !b.down {
                out.push(b.command.clone());
            } else if !now_down
                && b.down
                && let Some(rest) = b.command.strip_prefix('+')
            {
                out.push(format!("-{rest}"));
            }
            b.down = now_down;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(resource: &str, command: &str, key: &str) -> ScriptKeyMapping {
        ScriptKeyMapping {
            resource: resource.to_owned(),
            command: command.to_owned(),
            description: format!("{command} test"),
            mapper: "keyboard".to_owned(),
            key: key.to_owned(),
        }
    }

    #[test]
    fn plain_and_hold_commands_fire_on_edges() {
        let mut reg = KeybindRegistry::new();
        let mut d = ScriptKeyDispatcher::new();
        let maps = vec![
            mapping("emotes", "emotes", "F3"),
            mapping("hands", "+handsup", "X"),
        ];
        assert!(d.sync(&maps, &mut reg));
        assert_eq!(d.binding_count(), 2);
        let f3 = reg.vk_for_action("emotes").unwrap();
        let x = reg.vk_for_action("handsup").unwrap();

        assert!(d.poll(|_| false, false).is_empty());
        assert_eq!(
            d.poll(|vk| vk == f3 || vk == x, false),
            vec!["emotes", "+handsup"]
        );
        // Held: no repeats.
        assert!(d.poll(|vk| vk == f3 || vk == x, false).is_empty());
        assert_eq!(d.poll(|_| false, false), vec!["-handsup"]);
    }

    #[test]
    fn suppression_blocks_presses_and_releases_holds() {
        let mut reg = KeybindRegistry::new();
        let mut d = ScriptKeyDispatcher::new();
        d.sync(&[mapping("hands", "+handsup", "X")], &mut reg);
        let x = reg.vk_for_action("handsup").unwrap();
        assert_eq!(d.poll(|vk| vk == x, false), vec!["+handsup"]);
        assert_eq!(d.poll(|vk| vk == x, true), vec!["-handsup"]);
        assert!(d.poll(|vk| vk == x, true).is_empty());
    }

    #[test]
    fn invalid_mappings_are_skipped_and_rebinds_apply() {
        let mut reg = KeybindRegistry::new();
        let mut d = ScriptKeyDispatcher::new();
        let maps = vec![
            mapping("a", "bad name!", "F5"),
            mapping("a", "-release_only", "F5"),
            mapping("a", "esc_cmd", "ESC"),
            ScriptKeyMapping {
                mapper: "PAD_DIGITALBUTTON".to_owned(),
                ..mapping("a", "pad", "F6")
            },
            mapping("a", "menu", "F7"),
        ];
        d.sync(&maps, &mut reg);
        assert_eq!(d.binding_count(), 1);
        assert!(!d.sync(&maps, &mut reg), "unchanged mappings are a no-op");

        reg.rebind("menu", "F9").unwrap();
        d.sync(&maps, &mut reg);
        let f9 = reg.vk_for_action("menu").unwrap();
        assert_eq!(d.poll(|vk| vk == f9, false), vec!["menu"]);
    }

    #[test]
    fn ww01_nui_focus_keeps_held_weaponwheel_until_physical_release_while_blocking_other_presses() {
        let mut reg = KeybindRegistry::new();
        let mut d = ScriptKeyDispatcher::new();
        d.sync(
            &[
                mapping("americasm-weaponwheel", "+weaponwheel", "TAB"),
                mapping("americasm-inventory", "+americasm_inventory", "I"),
            ],
            &mut reg,
        );
        let tab = reg.vk_for_action("weaponwheel").unwrap();
        let inv = reg.vk_for_action("americasm_inventory").unwrap();

        // Frame 1: physical Tab press opens weapon wheel.
        assert_eq!(
            d.poll_with_hold_policy(|vk| vk == tab, false, false),
            vec!["+weaponwheel"]
        );

        // Frame 2 (+16 ms): weapon wheel called SetNuiFocus(true, true) -> suppress_new_presses=true,
        // force_release_holds=false. Tab is STILL physically held: MUST NOT emit premature -weaponwheel!
        assert!(
            d.poll_with_hold_policy(|vk| vk == tab, true, false).is_empty(),
            "WW-01: NUI focus must NOT synthesize premature -weaponwheel while Tab is held"
        );

        // Pressing another keybind (I) while NUI is focused must still be suppressed.
        assert!(
            d.poll_with_hold_policy(|vk| vk == tab || vk == inv, true, false).is_empty(),
            "new presses for other keybinds must remain suppressed under NUI focus"
        );

        // Physical release of Tab (500 ms later) while NUI is still focused MUST emit -weaponwheel.
        assert_eq!(
            d.poll_with_hold_policy(|_| false, true, false),
            vec!["-weaponwheel"]
        );

        // Subsequent idle frame emits nothing.
        assert!(d.poll_with_hold_policy(|_| false, false, false).is_empty());
    }

    #[test]
    fn ww01_force_release_holds_emits_release_when_pause_or_console_opens() {
        let mut reg = KeybindRegistry::new();
        let mut d = ScriptKeyDispatcher::new();
        d.sync(
            &[mapping("americasm-weaponwheel", "+weaponwheel", "TAB")],
            &mut reg,
        );
        let tab = reg.vk_for_action("weaponwheel").unwrap();

        assert_eq!(
            d.poll_with_hold_policy(|vk| vk == tab, false, false),
            vec!["+weaponwheel"]
        );
        // Pause / F8 console / chat opens while Tab is still held -> force_release_holds=true.
        assert_eq!(
            d.poll_with_hold_policy(|vk| vk == tab, true, true),
            vec!["-weaponwheel"]
        );
        assert!(d.poll_with_hold_policy(|vk| vk == tab, true, true).is_empty());
    }
}
