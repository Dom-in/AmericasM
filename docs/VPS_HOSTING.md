# Hosting AmericasM on a Linux VPS

How the project's own test server runs (Ubuntu 24.04, systemd). It hosts the game server, the
masterlist and the web panel on one machine, next to other services that are left alone.
No addresses or secrets are in this file: put your own in the places marked `<…>`.

## Listing a server on another host

New servers are listed by default (`visibility = "public"`). Set `visibility = "private"`
to keep a server off the list. To be listed, provide your own public game address in the
config file. Replace the example IPv4 address with yours. In `server.cfg` (what a first launch
creates):

```cfg
visibility public
sv_endpoint "203.0.113.10:30120"
```

The same in `server.toml`:

```toml
[visibility]
visibility = "public"
public_endpoint = "203.0.113.10:30120"
```

Leave `masterlist_url` unset to use `https://americasm.tech`. The server posts signed
heartbeats over HTTPS. The IP in `public_endpoint` must match the outbound public IP
of the server. Check [the server list](https://americasm.tech/servers) after
the first heartbeat. The loopback URL below only applies when you run your own
directory on the same host.

## Layout

| What | Where |
|---|---|
| Binaries | `/opt/americasm/bin/{americasm-server,americasm-webpanel,americasm-masterlist}` |
| Bundled resources | `/opt/americasm/resources` |
| Server data (db, `server_identity.key`, `server.toml` or `server.cfg`, backups) | `/var/lib/americasm/server` |
| Masterlist state | `/var/lib/americasm/masterlist` |
| Secrets (RCON password, admin token, masterlist owner token) | `/etc/americasm/{server,webpanel,masterlist}.env`, `root:americasm`, mode 640 |
| Units | `americasm-server`, `americasm-webpanel`, `americasm-masterlist` |

All three run as the system user `americasm` (no shell, no root) with `NoNewPrivileges` and
`ProtectSystem=strict`; each may write only its own data folder.

## Build

The server and web panel build from this repository, the masterlist from AmericasM-Ops
(`main`). On the VPS: `cargo build --release -p americasm-server -p americasm-webpanel` here and
`cargo build --release -p americasm-masterlist` in the Ops checkout. A private repository can be
sent as a git bundle (`git bundle create ops.bundle origin/main`, `scp`, then `git fetch`).

## Ports

| Port | Bound to | Open in the firewall |
|---|---|---|
| 30120/udp game | all | yes |
| 30120/tcp connect page for browsers | all | optional |
| 30122/tcp asset/resource HTTP | all | yes |
| 30123 admin API, 30125 RCON, 40120 built-in panel | 127.0.0.1 | no |
| 30121 web panel | docker bridge (reverse proxy in front) | bridge only |
| 30130 masterlist | all | bridge only (public through the reverse proxy) |

Reach the admin side with an SSH tunnel, e.g. `ssh -L 30123:127.0.0.1:30123 <host>`.

Behind the reverse proxy every panel visitor arrives from the proxy's address. So that one
stranger's wrong tokens don't lock everyone out of the panel, tell the panel which proxy to
believe and have the proxy pass the real client address:

- `/etc/americasm/webpanel.env`: `AMERICASM_WEBPANEL_TRUSTED_PROXIES=172.16.0.0/12` (the
  docker bridge range the proxy connects from).
- In the proxy's panel block, the same two lines the Scripts route uses (Cloudflare in front):
  `request_header X-AmericasM-Client-IP {remote_host}` and
  `request_header @cf X-AmericasM-Client-IP {http.request.header.CF-Connecting-IP}`, where
  `@cf` matches Cloudflare's IP ranges. Put both lines and the `reverse_proxy` inside
  `route { }`: otherwise Caddy runs the plain line last and the panel only sees Cloudflare.

## The config file (the parts that matter)

The test server predates `server.cfg` and keeps its `server.toml`, which still works. A new
server folder gets a commented `server.cfg` on first launch; the same settings there are:

```cfg
sv_hostname "AmericasM Test"
sv_maxclients 8
tick_rate_hz 25
visibility public-whitelisted
sv_endpoint "<public-ip>:30120"
sv_masterlist "http://127.0.0.1:30130"
add_whitelist cta:<your identity>
rcon_bind "127.0.0.1:30125"
admin_api_bind "127.0.0.1:30123"
```

The test server's `server.toml`:

```toml
name = "AmericasM Test"
max_players = 8
tick_rate_hz = 25
visibility = "public-whitelisted"
public_endpoint = "<public-ip>:30120"
masterlist_url = "http://127.0.0.1:30130"
whitelist_ids = ["cta:<your identity>"]
rcon_bind = "127.0.0.1:30125"
admin_api_bind = "127.0.0.1:30123"
```

Unit start line: `americasm-server --non-interactive --config /var/lib/americasm/server/server.toml
--resources-dir /opt/americasm/resources`, `EnvironmentFile=/etc/americasm/server.env`. For a new
server use `--config /var/lib/americasm/server/server.cfg`; the file is created on the first start.

## Moving an existing server here

Copy the old database and `server_identity.key` into `/var/lib/americasm/server` (owner
`americasm`, mode 600). Keeping the key keeps the server id, so players' clients still trust it;
the whitelist, characters and money come along with the database. A database named
`cta_server.db` is used as is.

## Checks after a change

1. `systemctl is-active americasm-masterlist americasm-server americasm-webpanel`
2. `ss -lunpt | grep -E ':3012|:30130|:40120'`: ports as in the table.
3. `curl https://<masterlist-host>/v1/servers` lists the server.
4. In the game: Home shows it as featured server; Connect joins (tested 2026-12-12).

## Backup and rollback

Before replacing anything, the old data, units and install tree were packed under
`/root/americasm-backup-YYYYMMDD/`. To go back to the old install:

1. `systemctl stop americasm-webpanel americasm-server americasm-masterlist`
2. `tar -xzf /root/americasm-backup-YYYYMMDD/systemd-units.tgz -C /`
3. `systemctl daemon-reload && systemctl start americasm-masterlist americasm-server americasm-webpanel`

The old binaries and data were left in place, so this needs nothing else. Game data backups:
see `SERVER_ADMIN_GUIDE.md` section 10.
