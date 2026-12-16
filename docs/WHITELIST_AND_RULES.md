# Built-In Whitelist Applications (F02)

Built-in whitelist applications let players apply for access to private/whitelisted AmericasM servers directly inside the Server Browser, without external web forms or third-party account linking.

### Turning the whitelist on (`sv_whitelist`)

Applications only matter when the server is whitelisted. `sv_whitelist true` means only whitelisted identities may join, and the server is marked "Whitelist" on americasm.tech. `sv_whitelist false` lets anyone join.

- Set it at start-up with `sv_whitelist true` in `server.cfg` (`sv_whitelist_only` also works) or `whitelist_enabled = true` under `[visibility]` in `server.toml`.
- Change it while the server runs with `sv_whitelist true|false` or `set sv_whitelist ...` in the server console, RCON or the web panel console. `sv_whitelist` alone prints the current value.
- The next join attempt uses the new value. Players already in the server stay connected.
- The value is saved to `server.toml` (`whitelist_enabled`) or `server.cfg` (`sv_whitelist`), and the masterlist gets an update at once so the listing changes within seconds.
- A player whose application is accepted can join, like an identity added with `whitelist add <cta:id>`.

### Architecture

- **Browser Client & Wire Protocol (`crates/americasm-browser/src/whitelist_client.rs`):**
  - Ed25519-authenticated envelopes (`SignedApplicationSubmit`, `SignedApplicationWithdraw`, `SignedApplicationStatusQuery`, `SignedNotificationAck`) using domain separation `AMERICASM-WHITELIST-APP-V1\0`, canonical `cta:<32-hex>` identity derivation, 120-second skew window, server-ID binding (prevents cross-server replay), and 16-byte nonces.
  - Pure-Rust HTTP/1.1 client (`WhitelistBrowserClient`) with bounded 256 KiB response caps targeting `/v1/whitelist/{form,apply,withdraw,status,notifications/ack}`.
- **Server Engine & Persistence (`apps/americasm-server/src/whitelist_apps.rs`):**
  - Opt-in by server owner (`enabled: false` by default).
  - Configurable forms up to 16 fields (`short_text`, `long_text`, `select`, `checkbox`) with server-side validation, length caps, and control-character rejection.
  - Strict state machine (`pending` -> `accepted` | `rejected` | `withdrawn`) with optimistic concurrency (`revision` + `expected_revision`) and automatic expiry enforcement before any approval can succeed.
  - Live RBAC re-checks (`ReviewerRole`: `viewer`, `moderator`, `admin`, `superadmin`) on every review, config update, and deletion.
  - Duplicate-pending prevention, rejection/withdrawal cooldowns, decision notification queue with signed acknowledgement, configurable retention purge & manual record/identity deletion, and SQLite WAL persistence (`whitelist_app_config`, `whitelist_applications`, `whitelist_app_notifications`).
  - Optional Discord webhook notifications validated strictly for HTTPS + allowlisted Discord hosts + SSRF protection, redacted in all UI/audit/API outputs, and dispatched off-tick via `WebhookHandle`.
- **Admin WebPanel (`apps/americasm-webpanel/src/whitelist_routes.rs`, `apps/americasm-webpanel/web/whitelist_apps.js`):**
  - Routes `/api/whitelist/applications`, `/api/whitelist/applications/config`, `/api/whitelist/applications/review`, `/api/whitelist/applications/delete`, `/api/whitelist/applications/purge`, plus `/whitelist_apps.js`.
  - Strict CSP (`default-src 'self'`), zero inline scripts/styles, `textContent`/`createElement` only, 100% English Flat Industrial UI.

### HTTP API Contracts

#### Player-Facing Endpoints (Server Browser -> Server)

| Method & Path | Auth | Purpose |
| :--- | :--- | :--- |
| `GET /v1/whitelist/form` | Public (opt-in) | Returns `ApplicationFormSpec` (never exposes secrets) |
| `POST /v1/whitelist/apply` | Ed25519 signed (`SignedApplicationSubmit`) | Submits a new `Pending` application |
| `POST /v1/whitelist/withdraw` | Ed25519 signed (`SignedApplicationWithdraw`) | Withdraws caller's own `Pending` application |
| `POST /v1/whitelist/status` | Ed25519 signed (`SignedApplicationStatusQuery`) | Returns whitelist status, cooldown, history, unread notifications |
| `POST /v1/whitelist/notifications/ack` | Ed25519 signed (`SignedNotificationAck`) | Marks decision notifications as read |

#### Admin WebPanel Endpoints (WebPanel -> Server Admin REST API)

| Method & Path | Minimum Role | Purpose |
| :--- | :--- | :--- |
| `GET /api/whitelist/applications` | `Moderator` | Paginated application queue (`status`, `q`, `limit`, `offset`) |
| `GET /api/whitelist/applications/config` | `Moderator` | Redacted form & policy configuration |
| `POST /api/whitelist/applications/review` | `Moderator` (and live server `min_review_role`) | Accept or reject with `expected_revision` conflict check |
| `POST /api/whitelist/applications/config` | `Admin` | Update opt-in toggle, questions, cooldowns, expiry, retention, Discord webhook |
| `POST /api/whitelist/applications/delete` | `Admin` | Delete a single application or all data for a canonical `cta:` identity |
| `POST /api/whitelist/applications/purge` | `Admin` | Sweep expired pending apps and purge aged terminal records |

### Security & Edge-Case Invariants

1. **Identical Display Names:** Primary key is always canonical Ed25519 `cta:<32-hex>` identity; display names are advisory metadata only.
2. **Stale-Tab Approve After Withdrawal:** Optimistic revision mismatch returns HTTP `409` (`StaleRevision`) and terminal state check returns HTTP `409` (`InvalidTransition`), never adding withdrawn applicants to the whitelist.
3. **Expired Applications:** Checked before approval/withdrawal; expired apps transition to expired/rejected, return HTTP `409` (`ApplicationExpired`), and do not trigger rejection cooldowns.
4. **Live Permission Changes:** Reviewer role is verified on every mutation; downgraded staff receive HTTP `403` (`PermissionDenied`) immediately.
5. **Reconnects & Restarts:** Application history and unread notifications persist in SQLite WAL and follow the player's Ed25519 keypair across reconnects and display-name changes.
6. **Discord Webhook Safety:** Strictly enforces HTTPS, allowlisted Discord hosts (`discord.com`, `discordapp.com`, `ptb.discord.com`, `canary.discord.com`), SSRF IP blocking, secret redaction in UI/API/audit logs, and off-tick dispatch via `WebhookHandle`.
