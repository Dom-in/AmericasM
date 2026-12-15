# Hosting AmericasM on Pterodactyl

The egg in [`deploy/pterodactyl/egg-americasm.json`](../deploy/pterodactyl/egg-americasm.json) runs the
dedicated server from a Pterodactyl (or Pelican) panel. It downloads the Linux server build from the
[GitHub releases](https://github.com/Vonsek/AmericasM/releases), checks it against
`SHA256SUMS-servers.txt`, and starts it in the standard yolk images.

## Import

1. In the admin area open **Nests**, pick or create a nest, and choose **Import Egg**.
2. Upload `egg-americasm.json`.
3. Create a server with the egg. One allocation is enough.

The install downloads the release for the node's CPU (x86_64 or aarch64). Reinstall the server to
update it. A reinstall replaces the binaries and the bundled `americasm-*` resources, and keeps
`server.toml`, the database, the server identity key and any resource with another name.
Give a bundled resource you have changed a new folder name so an update does not overwrite it.

## Ports

| Port | Protocol | What |
|---|---|---|
| Primary allocation | UDP | Game traffic and voice |
| Primary allocation (same number) | TCP | Resource downloads for joining players |
| 40120 inside the container | TCP | Built-in web admin panel, not exposed by default |

The server tells clients which TCP port serves the resource downloads, so game and downloads can
share one allocation. Pterodactyl opens both TCP and UDP on every allocation.

To use the web admin panel from outside, add a second allocation and set **Web Panel Bind** to
`0.0.0.0:<that port>`. The login token is in `admin_token.txt` in the File Manager. Set it to `off`
to turn the panel off.

## Startup variables

| Variable | Default | Sets |
|---|---|---|
| Server Name | AmericasM Dedicated Server | Name in the server browser and the welcome banner |
| Max Players | 64 | Most players at once (1 to 1024) |
| Tick Rate | 25 | Server updates per second (5 to 120) |
| Population Mode | vehicles | Synced ambient population: `off`, `vehicles` or `full` |
| Visibility | public | `private`, `public` or `public-whitelisted` |
| Web Panel Bind | 127.0.0.1:40120 | Where the built-in web admin panel listens |
| Version | latest | Release tag to install, such as `v3.0.0` |

Server Name, Max Players and Tick Rate are passed on the command line. Population Mode and
Visibility are written into `server.toml` each time the server starts. Everything else stays in
`server.toml`, which you can edit in the File Manager. AmericasM has no license key.

## Listing the server publicly

New servers are listed by default (**Visibility** `public`). Set it to `private` to keep the server
off the list. To be listed, add your node's public address to `server.toml` under
`[visibility]`, for example `public_endpoint = "203.0.113.10:30120"` with your own address and port.
See [Hosting on a Linux VPS](VPS_HOSTING.md#listing-a-server-on-another-host) for the details.

## Images

| Image | Notes |
|---|---|
| `ghcr.io/parkervcp/yolks:ubuntu` | Ubuntu 24.04, the default |
| `ghcr.io/parkervcp/yolks:debian` | Debian 13 |

The server needs glibc 2.39 or newer, so older Debian 12 or Ubuntu 22.04 images do not work.
C# resources also need the .NET runtime, which these images do not include. Lua resources need
nothing extra.

## Console

The panel console is the server console. `status`, `players`, `resources`, `restart <resource>`
and `help` work there. The panel's Stop button shuts the server down cleanly.
