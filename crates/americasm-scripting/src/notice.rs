//! On-screen notifications from scripts: `Notify` on the client, `NotifyPlayer` on the server.
//!
//! A notice is a body with an optional title, a type (its colour) and how long it stays. The
//! server sends one to clients as the system event [`EVENT_NOTIFY`], which only the engine can
//! send (scripts cannot use the reserved `__am:` prefix), with [`HudNotice::to_args`] as its
//! arguments.

use crate::ScriptValue;

/// The system event a server notice travels in.
pub const EVENT_NOTIFY: &str = "__am:notify";

/// How long a notice stays when the script does not say.
pub const DEFAULT_NOTICE_MS: u32 = 6_000;
/// The shortest and longest a notice may stay.
pub const MIN_NOTICE_MS: u32 = 1_000;
pub const MAX_NOTICE_MS: u32 = 30_000;
/// The longest title, in bytes.
pub const MAX_NOTICE_TITLE_BYTES: usize = 64;

/// A notice's type: its colour.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NoticeKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl NoticeKind {
    /// The type a script names: `info` (or `inform`, as ox_lib says), `success`, `warning`
    /// (`warn`), `error`; case ignored, anything else is `info`.
    pub fn from_word(word: &str) -> Self {
        match word.trim().to_ascii_lowercase().as_str() {
            "success" | "ok" => Self::Success,
            "warning" | "warn" => Self::Warning,
            "error" | "err" => Self::Error,
            _ => Self::Info,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// One notice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HudNotice {
    /// Empty: no title line.
    pub title: String,
    pub body: String,
    pub kind: NoticeKind,
    pub duration_ms: u32,
}

impl HudNotice {
    /// A notice of `text` alone (as `ShowNotification` shows it).
    pub fn text(text: &str) -> Self {
        Self::new("", text, NoticeKind::Info, DEFAULT_NOTICE_MS)
    }

    /// A notice, its texts trimmed and cut to size and its time kept in bounds.
    pub fn new(title: &str, body: &str, kind: NoticeKind, duration_ms: u32) -> Self {
        Self {
            title: cut(title.trim(), MAX_NOTICE_TITLE_BYTES).to_owned(),
            body: cut(body.trim(), crate::MAX_HUD_TEXT_BYTES).to_owned(),
            kind,
            duration_ms: duration_ms.clamp(MIN_NOTICE_MS, MAX_NOTICE_MS),
        }
    }

    /// Whether there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.title.is_empty() && self.body.is_empty()
    }

    /// The notice as event arguments: `body, title, type, duration_ms`.
    pub fn to_args(&self) -> Vec<ScriptValue> {
        vec![
            ScriptValue::Str(self.body.clone()),
            ScriptValue::Str(self.title.clone()),
            ScriptValue::Str(self.kind.word().to_owned()),
            ScriptValue::Int(i64::from(self.duration_ms)),
        ]
    }

    /// A notice back from [`HudNotice::to_args`]; `None` when it has no text.
    pub fn from_args(args: &[ScriptValue]) -> Option<Self> {
        let text = |i: usize| match args.get(i) {
            Some(ScriptValue::Str(s)) => s.as_str(),
            _ => "",
        };
        let ms = match args.get(3) {
            Some(ScriptValue::Int(n)) => u32::try_from(*n).unwrap_or(MAX_NOTICE_MS),
            _ => DEFAULT_NOTICE_MS,
        };
        let n = Self::new(text(1), text(0), NoticeKind::from_word(text(2)), ms);
        (!n.is_empty()).then_some(n)
    }
}

fn cut(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_read_as_scripts_name_them() {
        assert_eq!(NoticeKind::from_word("inform"), NoticeKind::Info);
        assert_eq!(NoticeKind::from_word("SUCCESS"), NoticeKind::Success);
        assert_eq!(NoticeKind::from_word("warn"), NoticeKind::Warning);
        assert_eq!(NoticeKind::from_word("error"), NoticeKind::Error);
        assert_eq!(NoticeKind::from_word("purple"), NoticeKind::Info);
    }

    #[test]
    fn a_notice_survives_its_event_and_stays_in_bounds() {
        let n = HudNotice::new(" Bank ", "Paid $50", NoticeKind::Success, 50);
        assert_eq!(n.title, "Bank");
        assert_eq!(n.duration_ms, MIN_NOTICE_MS);
        assert_eq!(HudNotice::from_args(&n.to_args()), Some(n));
        let long = HudNotice::new(
            &"é".repeat(100),
            &"x".repeat(1000),
            NoticeKind::Info,
            99_999,
        );
        assert!(long.title.len() <= MAX_NOTICE_TITLE_BYTES);
        assert!(long.body.len() <= crate::MAX_HUD_TEXT_BYTES);
        assert_eq!(long.duration_ms, MAX_NOTICE_MS);
        assert_eq!(HudNotice::from_args(&[]), None);
        assert_eq!(
            HudNotice::from_args(&[ScriptValue::Str("hi".into())]),
            Some(HudNotice::text("hi"))
        );
    }
}
