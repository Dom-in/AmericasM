# Masterlist API (what a server sends)

This page is the contract between an AmericasM server and the masterlist / website at `https://americasm.tech`. It lists what the server sends, how to check that it is genuine, and what the website must do with the privacy settings.

A server sends nothing when it is private (no `masterlist_url`). Use an `https://` masterlist URL in production: the server then talks TLS and checks the certificate. `http://` works too and is meant for local tests.

## Server ID

Every server has an Ed25519 key, kept in `server_identity.key` next to `server.toml` (`server_key_path` changes the file). The server ID is `cta:` followed by the first 16 bytes of `BLAKE3(public key)` in lowercase hex, for example `cta:840584b718a47ed5412044d3d9e960c0`.

- The ID stays the same as long as the key file is kept. It survives restarts, IP changes and port changes.
- Treat it as the permanent ID of the server: use it in URLs such as `https://americasm.tech/join/<server_id>` and as the database key.
- Accept a message only when `server_id` matches the `ed25519_pub_hex` in it. Recompute the ID from the key; never trust the string alone.

## 1. Heartbeat: `POST /v1/heartbeat`

Sent every 20 seconds. It carries `server_id`, `ed25519_pub_hex`, `name`, `endpoint` (`host:port` for joining), `profile`, `players`, `max_players`, `tags`, `whitelisted`, `timestamp_unix`, the optional showcase fields and `signature_hex`.

The signed digest and its exact field order are defined in `heartbeat_digest` in `crates/americasm-proto/src/browser.rs`, with the domain `LMP2-masterlist-heartbeat-v1`. This page does not change the heartbeat. Masterlists that already accept it keep working.

Reject a heartbeat whose `timestamp_unix` is more than a minute or two away from your clock. That stops someone from replaying an old one.

## 2. Server details: `POST /v1/server-details`

Sent right after a heartbeat that the masterlist accepted (2xx), and only when one of these is true:

- something in the body changed (a resource started or stopped, a player joined or left, a privacy setting changed), or
- 120 seconds have passed since the last details.

Comparing for changes ignores `timestamp_unix`. A busy server therefore sends one small extra request per change and otherwise one every two minutes.

Request:

```http
POST /v1/server-details HTTP/1.1
Content-Type: application/json
X-AmericasM-Signature: <128 hex chars>

{"server_id":"cta:840584b718a47ed5412044d3d9e960c0",
 "ed25519_pub_hex":"79e4...9e1a",
 "timestamp_unix":1797381082,
 "privacy":{"hide_endpoint":true,"hide_player_names":true},
 "resource_count":2,
 "resources":[{"name":"chat","state":"started"},{"name":"racing","state":"stopped"}],
 "player_count":2,
 "max_players":64,
 "players":[{"id":3,"name":"Player"},{"id":7,"name":"Player"}]}
```

The body is one line on the wire; it is wrapped above only to fit the page.

| Field | Meaning |
| --- | --- |
| `server_id`, `ed25519_pub_hex` | Same as in the heartbeat. |
| `timestamp_unix` | When the body was built (seconds). Reject old ones as with the heartbeat. Keep the newest per server. |
| `privacy.hide_endpoint` | `sv_privacy` / `privacy` is on. See below. |
| `privacy.hide_player_names` | `sv_privacy_player` / `privacy_player` is on. Every name is then `"Player"`. |
| `resource_count` | How many resources the server found (exact, even if the list is cut). |
| `resources` | Every resource, sorted by name (byte order), each `"started"` or `"stopped"`. Always sent. A server cannot hide it. |
| `player_count` | Players online right now (exact). |
| `max_players` | Player slots. |
| `players` | One entry per connected player, sorted by `id`. `id` is the server's player id and differs for each player, also when every name is `"Player"`. |

Limits: the lists hold at most 1024 entries each, while the counts stay exact. Names are cut to 64 bytes.

### Checking the signature

1. Parse the body. Take `ed25519_pub_hex`, check that it derives `server_id` (see Server ID), and check that it is the key you already hold for that server from its heartbeat.
2. Compute `digest = BLAKE3("LMP2-masterlist-details-v1" || body)`, using the raw body bytes exactly as received, before any JSON re-encoding.
3. Verify `X-AmericasM-Signature` (hex, 64 bytes) as a strict Ed25519 signature of `digest` with that key.
4. Reject on any failure. Answer `2xx` on success.

Example in Python (`blake3` and `pynacl`):

```python
import blake3, json
from nacl.signing import VerifyKey

def verify_details(body: bytes, sig_hex: str, known_pub_hex: str) -> dict:
    data = json.loads(body)
    pub = bytes.fromhex(data["ed25519_pub_hex"])
    if data["ed25519_pub_hex"] != known_pub_hex:
        raise ValueError("unknown key for this server")
    if data["server_id"] != "cta:" + blake3.blake3(pub).digest()[:16].hex():
        raise ValueError("server_id does not match the key")
    digest = blake3.blake3(b"LMP2-masterlist-details-v1" + body).digest()
    VerifyKey(pub).verify(digest, bytes.fromhex(sig_hex))  # raises on a bad signature
    return data
```

### Older masterlists

A masterlist without this endpoint answers `404`. The server logs that once at debug level and keeps sending heartbeats as before. Nothing breaks on either side.

## 3. What the website must do

### `sv_privacy true` (`hide_endpoint`)

- Never put the `endpoint` from the heartbeat in a page, page source, public API, sitemap or log that others can read.
- Link to `https://americasm.tech/join/<server_id>` instead. That page resolves the endpoint on the server side and passes it to the launcher.
- When `hide_endpoint` is false, showing the address is fine, as today.
- Until a server sends its first details, treat it as `hide_endpoint: false`, the setting's default.

Be honest with server owners about one limit. Players still connect straight to the server over UDP, so anyone who joins can see the address in their own network tools. The setting keeps the address off the website and its APIs; it does not hide it from the game network.

### Resources

Show the list for every server, alphabetically, with each resource marked Started or Stopped. There is no setting to hide it.

### `sv_privacy_player true` (`hide_player_names`)

- Every name arrives as `"Player"`. Show them as they are: one row per player, with an exact count.
- With the setting off, real names arrive and should be shown.
- The server's own `/players.json` follows the same rule for requests without the players token.

## 4. Server settings

| `server.toml` | `server.cfg` | Default |
| --- | --- | --- |
| `privacy = true` | `sv_privacy true` | off |
| `privacy_player = true` | `sv_privacy_player true` | off |

The server enforces both settings when it builds the messages, so a website cannot get real names from a server that hides them.
