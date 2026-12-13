//! Language-agnostic scripting bridge & chat-attribution helpers for F06 Persistent Player Blocking.
//!
//! Kept in a dedicated module (zero edits to `host.rs`) so Lua/JS runtimes and `ResourceManager`
//! can enforce author-attributed chat filtering (`M2-F06-01`) and read-only block queries cleanly.

use americasm_proto::{MessageOrigin, PlayerId, classify_script_chat_origin};

use crate::docs::{ApiDocEntry, ApiParamDoc};
use crate::value::ScriptValue;

/// Read-only host query bridge for scripts that want to inspect active voice/text blocks
/// without ever exposing raw Ed25519 keys or cross-server `cta:` identities.
pub trait PlayerBlockQueryBridge: Send + Sync {
    /// Returns `true` when `listener` currently blocks voice audio from `speaker`.
    fn is_voice_blocked(&self, listener: PlayerId, speaker: PlayerId) -> bool;

    /// Returns `true` when `listener` currently blocks text chat from `origin`.
    /// Essential notices (`System`, `AdminAnnouncement`, `EssentialBroadcast`) always return `false`.
    fn is_text_blocked(&self, listener: PlayerId, origin: MessageOrigin) -> bool;
}

/// Resolves the [`MessageOrigin`] for a script-emitted outbound client chat event
/// (`cta:ui:chatMessage` or `cta:chat:proximity`) while honoring `origin_player` context
/// captured during `ResourceManager` dispatch (`M2-F06-01`).
///
/// - For `cta:ui:chatMessage`:
///   - `args[0]` = channel/author label (`Str`)
///   - `args[2]` = optional explicit sender `PlayerId` (`Int`: `0` = explicit system notice,
///     `> 0` = player sender).
///   - When `args[2]` is omitted (`args.len() <= 2`) AND `context_origin_player` is `Some(pid)`,
///     automatically attributes the message to `MessageOrigin::Player(pid)` so third-party 2-arg
///     RP scripts can NEVER bypass personal text blocks.
/// - For `cta:chat:proximity`:
///   - `args[0]` = sender `PlayerId` (`Int`).
///   - Falls back to `context_origin_player` if `args[0]` is missing/unparseable.
pub fn resolve_outbound_script_chat_origin(
    event_name: &str,
    args: &[ScriptValue],
    context_origin_player: Option<PlayerId>,
) -> Option<MessageOrigin> {
    if event_name == "cta:chat:proximity" {
        let explicit_pid = match args.first() {
            Some(ScriptValue::Int(v)) => u16::try_from(*v).ok().map(PlayerId),
            _ => None,
        };
        return Some(classify_script_chat_origin(
            PlayerId::SERVER,
            event_name,
            Some("me"),
            explicit_pid,
            context_origin_player,
        ));
    }

    if event_name == "cta:ui:chatMessage" {
        let channel = match args.first() {
            Some(ScriptValue::Str(s)) => Some(s.as_str()),
            _ => None,
        };
        let explicit_pid = match args.get(2) {
            Some(ScriptValue::Int(v)) => u16::try_from(*v).ok().map(PlayerId),
            _ => None,
        };
        return Some(classify_script_chat_origin(
            PlayerId::SERVER,
            event_name,
            channel,
            explicit_pid,
            context_origin_player,
        ));
    }

    None
}

/// Ensures an outbound `cta:ui:chatMessage` argument vector carries explicit 3rd-arg sender
/// metadata when emitted synchronously inside a player-triggered command or net event (`M2-F06-01`),
/// so both server filtering and client-side filtering agree on the exact author `PlayerId`.
pub fn ensure_chat_message_sender_arg(
    event_name: &str,
    args: &mut Vec<ScriptValue>,
    context_origin_player: Option<PlayerId>,
) {
    if event_name == "cta:ui:chatMessage"
        && args.len() == 2
        && let Some(pid) = context_origin_player
        && pid.is_valid()
    {
        args.push(ScriptValue::Int(i64::from(pid.raw())));
    }
}

/// Canonical scripting API metadata for F06 player-blocking helpers.
pub const PLAYER_BLOCKS_API_DOCS: &[ApiDocEntry] = &[
    ApiDocEntry {
        name: "IsPlayerVoiceBlocked",
        side: "server",
        category: "Player Blocking",
        summary: "Returns true if listenerPlayerId currently blocks voice audio from speakerPlayerId.",
        params: &[
            ApiParamDoc {
                name: "listenerPlayerId",
                lua_type: "integer",
                description: "Receiving player's numeric server ID.",
            },
            ApiParamDoc {
                name: "speakerPlayerId",
                lua_type: "integer",
                description: "Speaking player's numeric server ID.",
            },
        ],
        returns: "boolean",
        example: "if not IsPlayerVoiceBlocked(listener, speaker) then ... end",
    },
    ApiDocEntry {
        name: "IsPlayerTextBlocked",
        side: "server",
        category: "Player Blocking",
        summary: "Returns true if listenerPlayerId currently blocks non-essential text chat from senderPlayerId.",
        params: &[
            ApiParamDoc {
                name: "listenerPlayerId",
                lua_type: "integer",
                description: "Receiving player's numeric server ID.",
            },
            ApiParamDoc {
                name: "senderPlayerId",
                lua_type: "integer",
                description: "Authoring player's numeric server ID.",
            },
        ],
        returns: "boolean",
        example: "if not IsPlayerTextBlocked(listener, sender) then ... end",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_arg_player_triggered_chat_never_defaults_to_unblockable_system() {
        let mut args = vec![
            ScriptValue::Str("Admin".to_owned()),
            ScriptValue::Str("spoofed RP command message".to_owned()),
        ];
        // Third-party script calls 2-arg TriggerClientEvent("cta:ui:chatMessage", -1, author, msg)
        // inside PlayerId(7)'s command handler.
        let origin =
            resolve_outbound_script_chat_origin("cta:ui:chatMessage", &args, Some(PlayerId(7)));
        assert_eq!(origin, Some(MessageOrigin::Player(PlayerId(7))));

        ensure_chat_message_sender_arg("cta:ui:chatMessage", &mut args, Some(PlayerId(7)));
        assert_eq!(args.len(), 3);
        assert_eq!(args[2], ScriptValue::Int(7));
    }

    #[test]
    fn explicit_zero_sender_preserves_essential_system_notice_inside_player_command() {
        let args = vec![
            ScriptValue::Str("System".to_owned()),
            ScriptValue::Str("[DENIED] Slow down.".to_owned()),
            ScriptValue::Int(0),
        ];
        let origin =
            resolve_outbound_script_chat_origin("cta:ui:chatMessage", &args, Some(PlayerId(7)));
        assert_eq!(origin, Some(MessageOrigin::System));
        assert!(origin.unwrap().is_essential());
    }
}
