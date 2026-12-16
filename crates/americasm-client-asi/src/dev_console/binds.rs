//! Key binds that run console commands: `bind keyboard <key> "<command>"`, `unbind keyboard
//! <key>` and `rbind <resource> keyboard <key> "<command>"` (active only while that resource
//! runs). A bound command may be a sequence such as `"netgraph true; wait 500; cl_drawfps true"`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Most binds one table holds.
pub const MAX_BINDS: usize = 128;
/// Longest bound command, in characters.
pub const MAX_BIND_COMMAND_CHARS: usize = 256;
/// Longest single `wait`.
pub const MAX_WAIT: Duration = Duration::from_secs(60);
/// Most command sequences waiting at once.
pub const MAX_PENDING_SEQUENCES: usize = 32;
/// Most steps in one sequence.
pub const MAX_SEQUENCE_STEPS: usize = 32;

/// One key bind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bind {
    /// Canonical key name (`F5`, `G`, `NUM1`).
    pub key: String,
    pub vk: u32,
    pub command: String,
    /// `rbind`: the resource that must be running.
    pub resource: Option<String>,
}

/// Reads `keyboard <key>` into `(KEY, vk)`. Only the keyboard can be bound.
pub fn parse_keyboard_key(device: &str, key: &str) -> Result<(String, u32), String> {
    if !device.eq_ignore_ascii_case("keyboard") {
        return Err(format!(
            "'{device}' cannot be bound: only keyboard keys can (bind keyboard <key> \"<command>\")"
        ));
    }
    let (name, vk) = crate::keybinds::parse_bindable_key(key)?;
    if matches!(vk, 0x05 | 0x06) {
        return Err(format!("{name} is a mouse button, not a keyboard key"));
    }
    if matches!(vk, 0xA0..=0xA5) {
        return Err(format!("{name} is a modifier key and cannot be bound"));
    }
    if vk == 0x77 {
        return Err("F8 opens the console and cannot be bound".to_owned());
    }
    Ok((name, vk))
}

fn check_command(command: &str) -> Result<String, String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("the bound command is empty".to_owned());
    }
    if command.chars().count() > MAX_BIND_COMMAND_CHARS {
        return Err(format!(
            "the bound command is longer than {MAX_BIND_COMMAND_CHARS} characters"
        ));
    }
    if command.chars().any(char::is_control) {
        return Err("the bound command has control characters".to_owned());
    }
    Ok(command.to_owned())
}

fn check_resource(resource: &str) -> Result<String, String> {
    let r = resource.trim();
    if r.is_empty()
        || r.len() > 64
        || !r
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(format!("'{resource}' is not a valid resource name"));
    }
    Ok(r.to_owned())
}

/// The key binds of one console.
#[derive(Clone, Debug, Default)]
pub struct BindTable {
    binds: Vec<Bind>,
}

impl BindTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn list(&self) -> &[Bind] {
        &self.binds
    }

    pub fn is_empty(&self) -> bool {
        self.binds.is_empty()
    }

    /// Binds `key` (for `resource` when `Some`), replacing what that key ran for the same owner.
    pub fn bind(
        &mut self,
        resource: Option<&str>,
        device: &str,
        key: &str,
        command: &str,
    ) -> Result<Bind, String> {
        let (key, vk) = parse_keyboard_key(device, key)?;
        let command = check_command(command)?;
        let resource = resource.map(check_resource).transpose()?;
        let bind = Bind {
            key,
            vk,
            command,
            resource,
        };
        if let Some(existing) = self
            .binds
            .iter_mut()
            .find(|b| b.vk == bind.vk && b.resource == bind.resource)
        {
            *existing = bind.clone();
        } else {
            if self.binds.len() >= MAX_BINDS {
                return Err(format!("too many binds (max {MAX_BINDS})"));
            }
            self.binds.push(bind.clone());
        }
        Ok(bind)
    }

    /// Removes every bind on `key` (the player's own and the resources'). Returns how many.
    pub fn unbind(&mut self, device: &str, key: &str) -> Result<usize, String> {
        let (_, vk) = parse_keyboard_key(device, key)?;
        let before = self.binds.len();
        self.binds.retain(|b| b.vk != vk);
        Ok(before - self.binds.len())
    }

    /// The commands `vk` runs now: the player's own binds and the binds of running resources.
    pub fn commands_for_vk(&self, vk: u32, is_running: impl Fn(&str) -> bool) -> Vec<String> {
        self.binds
            .iter()
            .filter(|b| b.vk == vk)
            .filter(|b| b.resource.as_deref().is_none_or(&is_running))
            .map(|b| b.command.clone())
            .collect()
    }
}

/// One step of a command sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeqStep {
    Run(String),
    Wait(Duration),
}

/// Splits `a; wait 500; b` at the `;` outside double quotes. `wait <ms>` becomes a
/// [`SeqStep::Wait`] (at most [`MAX_WAIT`]); a `wait` without a valid number stays a command, so
/// the console says how to use it.
pub fn split_sequence(line: &str) -> Vec<SeqStep> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if in_quotes => {
                current.push(ch);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            ';' if !in_quotes => parts.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    parts.push(current);
    parts
        .into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .take(MAX_SEQUENCE_STEPS)
        .map(|p| {
            let mut words = p.split_whitespace();
            if words.next().is_some_and(|w| w.eq_ignore_ascii_case("wait"))
                && let Some(ms) = words.next().and_then(|n| n.parse::<u64>().ok())
                && words.next().is_none()
            {
                return SeqStep::Wait(Duration::from_millis(ms).min(MAX_WAIT));
            }
            SeqStep::Run(p)
        })
        .collect()
}

/// Sequences paused at a `wait`, run again by [`Scheduler::take_due`].
#[derive(Clone, Debug, Default)]
pub struct Scheduler {
    pending: Vec<(Instant, VecDeque<SeqStep>)>,
}

impl Scheduler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Keeps `rest` until `due`. `false` when too many sequences already wait.
    pub fn schedule(&mut self, due: Instant, rest: VecDeque<SeqStep>) -> bool {
        if rest.is_empty() {
            return true;
        }
        if self.pending.len() >= MAX_PENDING_SEQUENCES {
            return false;
        }
        self.pending.push((due, rest));
        true
    }

    /// The sequences whose wait is over, oldest first.
    pub fn take_due(&mut self, now: Instant) -> Vec<VecDeque<SeqStep>> {
        let mut due = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            if self.pending[i].0 <= now {
                due.push(self.pending.remove(i));
            } else {
                i += 1;
            }
        }
        due.sort_by_key(|(t, _)| *t);
        due.into_iter().map(|(_, s)| s).collect()
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_list_replace_and_unbind() {
        let mut t = BindTable::new();
        let b = t.bind(None, "keyboard", "f5", "netgraph true").unwrap();
        assert_eq!((b.key.as_str(), b.vk), ("F5", 0x74));
        t.bind(None, "KEYBOARD", "F5", "netgraph false").unwrap();
        assert_eq!(t.list().len(), 1);
        assert_eq!(t.list()[0].command, "netgraph false");
        t.bind(Some("myres"), "keyboard", "F5", "/hello").unwrap();
        assert_eq!(t.list().len(), 2);
        assert_eq!(t.unbind("keyboard", "f5").unwrap(), 2);
        assert!(t.is_empty());
    }

    #[test]
    fn bind_rejects_bad_devices_keys_and_commands() {
        let mut t = BindTable::new();
        assert!(t.bind(None, "mouse", "MOUSE4", "x").is_err());
        assert!(t.bind(None, "keyboard", "MOUSE4", "x").is_err());
        assert!(t.bind(None, "keyboard", "F8", "x").is_err());
        assert!(t.bind(None, "keyboard", "ESC", "x").is_err());
        assert!(t.bind(None, "keyboard", "LSHIFT", "x").is_err());
        assert!(t.bind(None, "keyboard", "NOPE", "x").is_err());
        assert!(t.bind(None, "keyboard", "G", "  ").is_err());
        assert!(t.bind(Some("bad res"), "keyboard", "G", "x").is_err());
        let long = "x".repeat(MAX_BIND_COMMAND_CHARS + 1);
        assert!(t.bind(None, "keyboard", "G", &long).is_err());
        assert!(t.is_empty());
    }

    #[test]
    fn resource_binds_fire_only_while_the_resource_runs() {
        let mut t = BindTable::new();
        t.bind(None, "keyboard", "G", "say hi").unwrap();
        t.bind(Some("shop"), "keyboard", "G", "/shop").unwrap();
        let running = |r: &str| r == "shop";
        let stopped = |_: &str| false;
        assert_eq!(
            t.commands_for_vk(u32::from(b'G'), running),
            vec!["say hi", "/shop"]
        );
        assert_eq!(t.commands_for_vk(u32::from(b'G'), stopped), vec!["say hi"]);
        assert!(t.commands_for_vk(u32::from(b'H'), running).is_empty());
    }

    #[test]
    fn sequences_split_on_semicolons_outside_quotes_and_read_waits() {
        let steps = split_sequence(r#"netgraph true; wait 250 ;say "a; b"; wait 99999999; wait x"#);
        assert_eq!(
            steps,
            vec![
                SeqStep::Run("netgraph true".to_owned()),
                SeqStep::Wait(Duration::from_millis(250)),
                SeqStep::Run(r#"say "a; b""#.to_owned()),
                SeqStep::Wait(MAX_WAIT),
                SeqStep::Run("wait x".to_owned()),
            ]
        );
        assert!(split_sequence(" ; ;").is_empty());
        assert_eq!(
            split_sequence("cmdlist"),
            vec![SeqStep::Run("cmdlist".to_owned())]
        );
        let many = vec!["a"; MAX_SEQUENCE_STEPS + 5].join(";");
        assert_eq!(split_sequence(&many).len(), MAX_SEQUENCE_STEPS);
    }

    #[test]
    fn scheduler_releases_sequences_in_due_order_and_is_bounded() {
        let mut s = Scheduler::new();
        let t0 = Instant::now();
        let seq = |c: &str| VecDeque::from(vec![SeqStep::Run(c.to_owned())]);
        assert!(s.schedule(t0 + Duration::from_millis(200), seq("late")));
        assert!(s.schedule(t0 + Duration::from_millis(100), seq("early")));
        assert!(s.take_due(t0).is_empty());
        let due = s.take_due(t0 + Duration::from_millis(300));
        assert_eq!(due, vec![seq("early"), seq("late")]);
        assert!(s.is_empty());
        for _ in 0..MAX_PENDING_SEQUENCES {
            assert!(s.schedule(t0, seq("x")));
        }
        assert!(!s.schedule(t0, seq("x")));
        assert!(
            s.schedule(t0, VecDeque::new()),
            "an empty rest needs no slot"
        );
    }
}
