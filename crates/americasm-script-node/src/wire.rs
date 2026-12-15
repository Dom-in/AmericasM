//! The line protocol with the Node host: one JSON object per line.

use std::collections::BTreeMap;

use americasm_proto::{BagTarget, NetEntityId, PlayerId};
use americasm_scripting::{ScriptError, ScriptValue};

/// Builds one JSON message to Node. Values go through [`ScriptValue::to_json`].
pub(crate) struct Out {
    text: String,
}

impl Out {
    pub(crate) fn new(kind: &str) -> Self {
        let mut text = String::with_capacity(64);
        text.push_str("{\"t\":");
        push_str(&mut text, kind);
        Self { text }
    }

    fn key(&mut self, key: &str) {
        self.text.push(',');
        push_str(&mut self.text, key);
        self.text.push(':');
    }

    pub(crate) fn str(mut self, key: &str, value: &str) -> Self {
        self.key(key);
        push_str(&mut self.text, value);
        self
    }

    pub(crate) fn num(mut self, key: &str, value: i64) -> Self {
        self.key(key);
        self.text.push_str(&value.to_string());
        self
    }

    pub(crate) fn flag(mut self, key: &str, value: bool) -> Self {
        self.key(key);
        self.text.push_str(if value { "true" } else { "false" });
        self
    }

    pub(crate) fn null(mut self, key: &str) -> Self {
        self.key(key);
        self.text.push_str("null");
        self
    }

    pub(crate) fn strs<'a>(mut self, key: &str, values: impl IntoIterator<Item = &'a str>) -> Self {
        self.key(key);
        self.text.push('[');
        for (i, v) in values.into_iter().enumerate() {
            if i > 0 {
                self.text.push(',');
            }
            push_str(&mut self.text, v);
        }
        self.text.push(']');
        self
    }

    pub(crate) fn value(mut self, key: &str, value: &ScriptValue) -> Result<Self, ScriptError> {
        self.key(key);
        self.text.push_str(&value.to_json()?);
        Ok(self)
    }

    /// Adds already-encoded JSON.
    pub(crate) fn raw(mut self, key: &str, json: &str) -> Self {
        self.key(key);
        self.text.push_str(json);
        self
    }

    pub(crate) fn line(mut self) -> String {
        self.text.push_str("}\n");
        self.text
    }
}

pub(crate) fn push_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// One message from Node.
pub(crate) struct In(pub(crate) BTreeMap<String, ScriptValue>);

impl In {
    pub(crate) fn parse(line: &str) -> Result<Self, ScriptError> {
        match ScriptValue::from_json(line)? {
            ScriptValue::Map(m) => Ok(Self(m)),
            _ => Err(ScriptError::InvalidPayload(
                "Node sent a message that is not an object".to_owned(),
            )),
        }
    }

    pub(crate) fn kind(&self) -> &str {
        self.str("t").unwrap_or("")
    }

    pub(crate) fn str(&self, key: &str) -> Option<&str> {
        match self.0.get(key) {
            Some(ScriptValue::Str(s)) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn int(&self, key: &str) -> Option<i64> {
        match self.0.get(key) {
            Some(ScriptValue::Int(n)) => Some(*n),
            Some(ScriptValue::Float(f)) if f.fract() == 0.0 && f.abs() < 9.0e15 => Some(*f as i64),
            _ => None,
        }
    }

    pub(crate) fn flag(&self, key: &str) -> bool {
        matches!(self.0.get(key), Some(ScriptValue::Bool(true)))
    }

    pub(crate) fn take(&mut self, key: &str) -> ScriptValue {
        self.0.remove(key).unwrap_or(ScriptValue::Null)
    }

    pub(crate) fn take_args(&mut self, key: &str) -> Vec<ScriptValue> {
        match self.take(key) {
            ScriptValue::Array(items) => items,
            ScriptValue::Null => Vec::new(),
            other => vec![other],
        }
    }
}

/// `g`, `p:<player>` or `e:<entity>`: how a state bag is named in Node.
pub(crate) fn bag_name(target: BagTarget) -> String {
    match target {
        BagTarget::Global => "g".to_owned(),
        BagTarget::Player(p) => format!("p:{}", p.0),
        BagTarget::Entity(e) => format!("e:{}", e.0),
    }
}

pub(crate) fn parse_bag_name(name: &str) -> Option<BagTarget> {
    if name == "g" {
        return Some(BagTarget::Global);
    }
    let (kind, id) = name.split_once(':')?;
    match kind {
        "p" => Some(BagTarget::Player(PlayerId(id.parse().ok()?))),
        "e" => Some(BagTarget::Entity(NetEntityId(id.parse().ok()?))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_escape_text_and_round_trip_values() {
        let line = Out::new("event")
            .num("id", 7)
            .str("name", "chat:\"hi\"\n\u{2028}")
            .value(
                "args",
                &ScriptValue::Array(vec![ScriptValue::Int(1), ScriptValue::Str("x".into())]),
            )
            .unwrap()
            .line();
        assert!(line.ends_with("}\n"));
        let msg = In::parse(line.trim_end()).unwrap();
        assert_eq!(msg.kind(), "event");
        assert_eq!(msg.int("id"), Some(7));
        assert_eq!(msg.str("name"), Some("chat:\"hi\"\n\u{2028}"));
    }

    #[test]
    fn bag_names_round_trip() {
        for t in [
            BagTarget::Global,
            BagTarget::Player(PlayerId(4)),
            BagTarget::Entity(NetEntityId(90_001)),
        ] {
            assert_eq!(parse_bag_name(&bag_name(t)), Some(t));
        }
        assert_eq!(parse_bag_name("q:1"), None);
        assert_eq!(parse_bag_name("p:x"), None);
    }
}
