//! Applies the server's script audio commands to this player's game: the game's volume and
//! mute (through [`crate::game_volume`]) and sounds from resource files (through
//! [`americasm_voice::script_sound::ScriptSoundPlayer`]).
//!
//! Volume and mute belong to the resource that set them: when that resource stops, the game
//! goes back to the player's level. Sounds stop with their resource. Everything resets on
//! disconnect.

use std::path::PathBuf;
use std::sync::Mutex;

use americasm_proto::ScriptAudioCmd;
use americasm_voice::script_sound::ScriptSoundPlayer;

/// Volume and mute requested by scripts, and who requested them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameAudioOverrides {
    /// `(resource, volume)` below full volume.
    pub volume: Option<(String, f32)>,
    /// Resource that muted the game.
    pub muted_by: Option<String>,
}

impl GameAudioOverrides {
    /// The scale for the game's sound: 0 while muted, else the script volume (1 when none).
    pub fn gain(&self) -> f32 {
        if self.muted_by.is_some() {
            0.0
        } else {
            self.volume.as_ref().map_or(1.0, |(_, v)| *v)
        }
    }

    /// Applies a volume or mute command; `false` for any other command.
    pub fn apply(&mut self, cmd: &ScriptAudioCmd) -> bool {
        match cmd {
            ScriptAudioCmd::Volume { resource, volume } => {
                self.volume = (*volume < 0.999).then(|| (resource.clone(), volume.clamp(0.0, 1.0)));
                true
            }
            ScriptAudioCmd::Mute { resource, muted } => {
                self.muted_by = muted.then(|| resource.clone());
                true
            }
            _ => false,
        }
    }

    /// Drops what `resource` set.
    pub fn resource_stopped(&mut self, resource: &str) {
        if self.volume.as_ref().is_some_and(|(r, _)| r == resource) {
            self.volume = None;
        }
        if self.muted_by.as_deref() == Some(resource) {
            self.muted_by = None;
        }
    }
}

struct ClientScriptAudio {
    overrides: GameAudioOverrides,
    player: Option<ScriptSoundPlayer>,
}

static STATE: Mutex<ClientScriptAudio> = Mutex::new(ClientScriptAudio {
    overrides: GameAudioOverrides {
        volume: None,
        muted_by: None,
    },
    player: None,
});

fn state() -> std::sync::MutexGuard<'static, ClientScriptAudio> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Applies one command. `resolve(resource, file)` finds the verified local copy of a sound.
pub fn apply(cmd: ScriptAudioCmd, resolve: impl Fn(&str, &str) -> Option<PathBuf>) {
    let mut st = state();
    if st.overrides.apply(&cmd) {
        crate::game_volume::set_game_gain(st.overrides.gain());
        return;
    }
    match cmd {
        ScriptAudioCmd::Play {
            resource,
            sound_id,
            file,
            volume,
            looped,
            fade_in,
        } => {
            let Some(path) = resolve(&resource, &file) else {
                crate::diag_log::log(
                    "script_sound",
                    &format!("resource={resource} file={file} err=not shipped by the resource"),
                );
                return;
            };
            let log_res = resource.clone();
            st.player
                .get_or_insert_with(|| ScriptSoundPlayer::new(!cfg!(windows)))
                .play_file(&resource, sound_id, path, volume, looped, fade_in, move |e| {
                    crate::diag_log::log(
                        "script_sound",
                        &format!("resource={log_res} file={file} err={e}"),
                    );
                });
        }
        ScriptAudioCmd::Stop { resource, sound_id } => {
            if let Some(p) = st.player.as_mut() {
                p.stop(&resource, sound_id);
            }
        }
        ScriptAudioCmd::StopAll { resource } => {
            if let Some(p) = st.player.as_mut() {
                p.stop_resource(&resource);
            }
        }
        ScriptAudioCmd::Volume { .. } | ScriptAudioCmd::Mute { .. } => {}
    }
}

/// A client resource stopped: its sounds end and its volume or mute is undone.
pub fn resource_stopped(resource: &str) {
    let mut st = state();
    if let Some(p) = st.player.as_mut() {
        p.stop_resource(resource);
    }
    let before = st.overrides.clone();
    st.overrides.resource_stopped(resource);
    if st.overrides != before {
        crate::game_volume::set_game_gain(st.overrides.gain());
    }
}

/// Left the server: every sound ends and the game is back at the player's level.
pub fn reset() {
    let mut st = state();
    if let Some(p) = st.player.as_mut() {
        p.clear();
    }
    if st.overrides != GameAudioOverrides::default() {
        st.overrides = GameAudioOverrides::default();
        crate::game_volume::set_game_gain(1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_follow_their_resource() {
        let mut o = GameAudioOverrides::default();
        assert_eq!(o.gain(), 1.0);
        o.apply(&ScriptAudioCmd::Volume {
            resource: "city".into(),
            volume: 0.3,
        });
        assert_eq!(o.gain(), 0.3);
        o.apply(&ScriptAudioCmd::Mute {
            resource: "door".into(),
            muted: true,
        });
        assert_eq!(o.gain(), 0.0);
        o.resource_stopped("city");
        assert_eq!(o.volume, None);
        assert_eq!(o.gain(), 0.0, "the mute from another resource stays");
        o.resource_stopped("door");
        assert_eq!(o.gain(), 1.0);
        o.apply(&ScriptAudioCmd::Volume {
            resource: "city".into(),
            volume: 1.0,
        });
        assert_eq!(o, GameAudioOverrides::default());
        assert!(!o.apply(&ScriptAudioCmd::StopAll {
            resource: "city".into()
        }));
    }
}
