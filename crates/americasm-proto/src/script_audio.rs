//! Server -> client audio commands from resource scripts (`SetPlayerGameVolume`,
//! `SetPlayerAudioMuted`, `PlayPlayerSound`, `StopPlayerSound`, `StopAllPlayerSounds`), and the
//! client -> server hit report on a script-spawned server ped.
//!
//! Audio commands ride a reliable [`EVENT_SCRIPT_AUDIO`] net event addressed to one player.
//! Payload: one op byte, then the op's fields, little-endian. Strings are a `u8` length and
//! UTF-8 bytes.

/// Reliable server -> client net event carrying one [`ScriptAudioCmd`].
pub const EVENT_SCRIPT_AUDIO: &str = "__americasm:script_audio";

/// Reliable attacker -> server report of a hit on a script-spawned server ped (`SpawnServerPed`).
/// The payload is a [`crate::NpcDamageWire`]; `damage` is a percent of the ped's health pool.
pub const EVENT_SERVER_PED_DAMAGE: &str = "__americasm:sped_dmg";

/// Longest resource name or file path carried in a command.
pub const MAX_SCRIPT_AUDIO_STR: usize = 200;

/// Longest fade-in a command may carry, in seconds.
pub const MAX_SCRIPT_AUDIO_FADE_SECS: f32 = 30.0;

const OP_VOLUME: u8 = 1;
const OP_MUTE: u8 = 2;
const OP_PLAY: u8 = 3;
const OP_STOP: u8 = 4;
const OP_STOP_ALL: u8 = 5;

/// One audio command for the receiving player's game.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptAudioCmd {
    /// The game's own sound volume, `0.0..=1.0`, set by `resource`.
    Volume { resource: String, volume: f32 },
    /// Game sound muted or restored by `resource`.
    Mute { resource: String, muted: bool },
    /// Plays `file` from `resource`'s downloaded files under `sound_id`.
    Play {
        resource: String,
        sound_id: u32,
        file: String,
        volume: f32,
        looped: bool,
        fade_in: f32,
    },
    /// Stops one sound `resource` started.
    Stop { resource: String, sound_id: u32 },
    /// Stops every sound `resource` plays.
    StopAll { resource: String },
}

fn put_str(out: &mut Vec<u8>, s: &str) -> Option<()> {
    if s.is_empty() || s.len() > MAX_SCRIPT_AUDIO_STR {
        return None;
    }
    out.push(s.len() as u8);
    out.extend_from_slice(s.as_bytes());
    Some(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?)).filter(|v| v.is_finite())
    }
    fn string(&mut self) -> Option<String> {
        let len = usize::from(self.u8()?);
        if len == 0 || len > MAX_SCRIPT_AUDIO_STR {
            return None;
        }
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }
    fn done(&self) -> bool {
        self.at == self.bytes.len()
    }
}

impl ScriptAudioCmd {
    /// The resource the command belongs to.
    pub fn resource(&self) -> &str {
        match self {
            Self::Volume { resource, .. }
            | Self::Mute { resource, .. }
            | Self::Play { resource, .. }
            | Self::Stop { resource, .. }
            | Self::StopAll { resource } => resource,
        }
    }

    /// Encodes the command; `None` for an empty or overlong name, a zero sound id or a
    /// non-finite number.
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(32);
        match self {
            Self::Volume { resource, volume } => {
                if !volume.is_finite() {
                    return None;
                }
                out.push(OP_VOLUME);
                put_str(&mut out, resource)?;
                out.extend_from_slice(&volume.clamp(0.0, 1.0).to_le_bytes());
            }
            Self::Mute { resource, muted } => {
                out.push(OP_MUTE);
                put_str(&mut out, resource)?;
                out.push(u8::from(*muted));
            }
            Self::Play {
                resource,
                sound_id,
                file,
                volume,
                looped,
                fade_in,
            } => {
                if *sound_id == 0 || !volume.is_finite() || !fade_in.is_finite() {
                    return None;
                }
                out.push(OP_PLAY);
                put_str(&mut out, resource)?;
                out.extend_from_slice(&sound_id.to_le_bytes());
                put_str(&mut out, file)?;
                out.extend_from_slice(&volume.clamp(0.0, 1.0).to_le_bytes());
                out.push(u8::from(*looped));
                out.extend_from_slice(
                    &fade_in.clamp(0.0, MAX_SCRIPT_AUDIO_FADE_SECS).to_le_bytes(),
                );
            }
            Self::Stop { resource, sound_id } => {
                if *sound_id == 0 {
                    return None;
                }
                out.push(OP_STOP);
                put_str(&mut out, resource)?;
                out.extend_from_slice(&sound_id.to_le_bytes());
            }
            Self::StopAll { resource } => {
                out.push(OP_STOP_ALL);
                put_str(&mut out, resource)?;
            }
        }
        Some(out)
    }

    /// Decodes a command, refusing trailing bytes and values out of range.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader { bytes, at: 0 };
        let op = r.u8()?;
        let resource = r.string()?;
        let cmd = match op {
            OP_VOLUME => Self::Volume {
                resource,
                volume: r.f32()?.clamp(0.0, 1.0),
            },
            OP_MUTE => Self::Mute {
                resource,
                muted: match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return None,
                },
            },
            OP_PLAY => {
                let sound_id = r.u32().filter(|&v| v != 0)?;
                let file = r.string()?;
                let volume = r.f32()?.clamp(0.0, 1.0);
                let looped = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                let fade_in = r.f32()?.clamp(0.0, MAX_SCRIPT_AUDIO_FADE_SECS);
                Self::Play {
                    resource,
                    sound_id,
                    file,
                    volume,
                    looped,
                    fade_in,
                }
            }
            OP_STOP => Self::Stop {
                resource,
                sound_id: r.u32().filter(|&v| v != 0)?,
            },
            OP_STOP_ALL => Self::StopAll { resource },
            _ => return None,
        };
        r.done().then_some(cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_round_trips() {
        let cmds = [
            ScriptAudioCmd::Volume {
                resource: "city".into(),
                volume: 0.25,
            },
            ScriptAudioCmd::Mute {
                resource: "city".into(),
                muted: true,
            },
            ScriptAudioCmd::Play {
                resource: "city".into(),
                sound_id: 7,
                file: "ui/theme.ogg".into(),
                volume: 0.5,
                looped: true,
                fade_in: 2.0,
            },
            ScriptAudioCmd::Stop {
                resource: "city".into(),
                sound_id: 7,
            },
            ScriptAudioCmd::StopAll {
                resource: "city".into(),
            },
        ];
        for cmd in cmds {
            let bytes = cmd.encode().expect("encodes");
            assert_eq!(ScriptAudioCmd::decode(&bytes), Some(cmd));
        }
    }

    #[test]
    fn bad_payloads_are_refused() {
        let ok = ScriptAudioCmd::Stop {
            resource: "city".into(),
            sound_id: 3,
        }
        .encode()
        .unwrap();
        let mut trailing = ok.clone();
        trailing.push(0);
        assert_eq!(ScriptAudioCmd::decode(&trailing), None);
        assert_eq!(ScriptAudioCmd::decode(&ok[..ok.len() - 1]), None);
        assert_eq!(ScriptAudioCmd::decode(&[]), None);
        assert_eq!(ScriptAudioCmd::decode(&[9, 1, b'a']), None);
        assert!(
            ScriptAudioCmd::Stop {
                resource: "city".into(),
                sound_id: 0
            }
            .encode()
            .is_none()
        );
        assert!(
            ScriptAudioCmd::StopAll {
                resource: String::new()
            }
            .encode()
            .is_none()
        );
        // A volume above 1 or a long fade is clamped, never passed through.
        let loud = ScriptAudioCmd::Volume {
            resource: "city".into(),
            volume: 5.0,
        }
        .encode()
        .unwrap();
        assert_eq!(
            ScriptAudioCmd::decode(&loud),
            Some(ScriptAudioCmd::Volume {
                resource: "city".into(),
                volume: 1.0
            })
        );
    }
}
