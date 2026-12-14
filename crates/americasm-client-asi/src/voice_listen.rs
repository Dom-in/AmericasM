//! Players client scripts hear directly, at any distance (radio and phone calls), and the
//! talking list scripts read. Scripts send [`EVENT_VOICE_LISTEN`]; the runtime hands the result
//! to the voice engine whenever it exists, including after it is created again.

use std::collections::HashMap;
use std::sync::Mutex;

use americasm_proto::PlayerId;
use americasm_scripting::ScriptValue;
use americasm_voice::LiveAudioEngine;

/// Local script event: `(serverId, gain, radio)`. A negative or missing gain ends it.
pub const EVENT_VOICE_LISTEN: &str = "__americasm:voice:listen";
/// Local event the runtime sends when the set of players heard talking changes: one list of
/// server ids.
pub const EVENT_VOICE_TALKING: &str = "__americasm:voice:talking";
/// Most players scripts can hear directly at once.
pub const MAX_DIRECT_SPEAKERS: usize = 128;

#[derive(Default)]
struct DirectState {
    wanted: HashMap<PlayerId, (f32, bool)>,
    changed: Vec<PlayerId>,
}

static STATE: Mutex<Option<DirectState>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut DirectState) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(DirectState::default))
}

fn number(v: &ScriptValue) -> Option<f64> {
    match *v {
        ScriptValue::Int(n) => Some(n as f64),
        ScriptValue::Float(f) if f.is_finite() => Some(f),
        _ => None,
    }
}

/// Parses an [`EVENT_VOICE_LISTEN`] request: the speaker and their gain and filter, or `None`
/// for "back to proximity".
pub fn parse_request(args: &[ScriptValue]) -> Option<(PlayerId, Option<(f32, bool)>)> {
    let id = args.first().and_then(number)?;
    if id.fract() != 0.0 || !(1.0..65_536.0).contains(&id) {
        return None;
    }
    let id = PlayerId(id as u16);
    let gain = args.get(1).and_then(number).unwrap_or(-1.0);
    let radio = matches!(args.get(2), Some(ScriptValue::Bool(true)));
    Some((id, (gain >= 0.0).then_some((gain as f32, radio))))
}

/// Records a script's request; the runtime applies it on its next voice step.
pub fn note_request(args: &[ScriptValue]) {
    let Some((id, direct)) = parse_request(args) else {
        return;
    };
    with_state(|st| {
        match direct {
            Some(d) => {
                if !st.wanted.contains_key(&id) && st.wanted.len() >= MAX_DIRECT_SPEAKERS {
                    return;
                }
                st.wanted.insert(id, d);
            }
            None => {
                st.wanted.remove(&id);
            }
        }
        if !st.changed.contains(&id) {
            st.changed.push(id);
        }
    });
}

/// Applies the requests made since the last call.
pub fn apply_changes(engine: &mut LiveAudioEngine) {
    with_state(|st| {
        for id in st.changed.drain(..) {
            engine.set_speaker_direct(id, st.wanted.get(&id).copied());
        }
    });
}

/// Applies every current request to a newly created engine.
pub fn apply_all(engine: &mut LiveAudioEngine) {
    with_state(|st| {
        st.changed.clear();
        for (&id, &d) in &st.wanted {
            engine.set_speaker_direct(id, Some(d));
        }
    });
}

/// Forgets a player who left.
pub fn forget(id: PlayerId) {
    with_state(|st| {
        st.wanted.remove(&id);
        st.changed.retain(|c| *c != id);
    });
}

/// Forgets everything (the session ended).
pub fn clear() {
    with_state(|st| {
        st.wanted.clear();
        st.changed.clear();
    });
}

/// The talking list as a script value, sorted by id.
pub fn talking_args(ids: &[PlayerId]) -> Vec<ScriptValue> {
    vec![ScriptValue::Array(
        ids.iter()
            .map(|id| ScriptValue::Int(i64::from(id.0)))
            .collect(),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listen_requests() {
        let req = |v: Vec<ScriptValue>| parse_request(&v);
        assert_eq!(
            req(vec![
                ScriptValue::Int(4),
                ScriptValue::Float(0.5),
                ScriptValue::Bool(true)
            ]),
            Some((PlayerId(4), Some((0.5, true))))
        );
        assert_eq!(
            req(vec![ScriptValue::Float(4.0), ScriptValue::Float(-1.0)]),
            Some((PlayerId(4), None))
        );
        assert_eq!(req(vec![ScriptValue::Int(4)]), Some((PlayerId(4), None)));
        assert_eq!(
            req(vec![ScriptValue::Int(0), ScriptValue::Float(1.0)]),
            None
        );
        assert_eq!(req(vec![ScriptValue::Float(2.5)]), None);
        assert_eq!(req(vec![ScriptValue::Str("4".into())]), None);
    }
}
