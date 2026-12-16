# AmericasM 3.2

3.2 is a free update. Players update on their own the next time they start AmericasM. 3.2 servers still accept 3.1 clients.

## Players

- **Other players walk instead of gliding.** Players walking near you now move with their own walking animation, instead of sliding along as if on ice.
- **Shooting other players' cars works.** Bullets now damage other players' cars: the body, the engine and the tyres.
- **No more players standing at the spawn while they load.** A player who is still behind their loading screen no longer shows up standing or falling at the spawn. They appear once they are in the world, and they can't shoot or be shot until then.
- **Server game files ask first.** The first time a server wants to load its own cars, maps or models into your game, the loading screen asks you (Allow / Play without them) and remembers your answer for that server. Servers verified on the server list skip the question.
- **Switching servers.** Once a server's own game files are loaded, the game can't unload them. Joining a different server now asks you to restart the game, instead of carrying the first server's files over. Rejoining the same server works as before.
- **Slow or far servers.** Server downloads that time out or drop are tried again, so a first join on a busy server no longer leaves resources unloaded.
- **Roleplay (ASX) servers.** A new player with no characters sees the character slots instead of an empty screen. The creator waits for the identity form, no longer opens a name box on top of the creator, and a new character starts at the spawn you picked instead of being pulled back to the creator. The welcome card waits until you have picked a character, so it no longer covers the character selector.
- **Client console (F8).** Press F8 for the client console: set and save console variables (`set`, `seta`), bind commands to keys (`bind`, `unbind`), and show the FPS counter, frame stats or the netgraph. Developer tools such as `resmon` need developer mode, which a server turns on with `setr sv_devMode true`. A server can't change your own console settings.
- **Server page in the launcher.** Clicking a server in the launcher opens its own page, like on the website, with the players online, the resources it runs and the Connect button.
- **Download cache.** Scripts and pages from servers are kept in a separate, scrambled cache, so the download cache can now use up to twice the disk space (at least 4 GB each for game files and for scripts).
- **Teleports.** A teleport you make yourself is no longer undone a moment later.
- **Fullscreen.** An attempted fix for server pages and menus that stopped drawing when the game runs in exclusive fullscreen. Not yet confirmed on every setup; please report if it still happens.
- **Launcher.** The launcher opens on the server list once the setup checklist is done. Setup and the launcher call the VODKA (or other host) folder the "Launcher folder", and the folder with the game itself the "Game files folder".
- **Browser connect page.** Opening a server's address and game port in a web browser shows the server's name, description and player count, with a Connect button.
- **Experimental builds.** Settings > Install & updates has an "Experimental builds" switch for test versions built from the development branch. Turn it off to go back to the normal version.

## Admins

- **The admin menu works.** Noclip, spectate, freeze and delete vehicle now do what the buttons say. A frozen player stays put, spectate keeps you on the ground beside the player, and an admin in noclip can't be killed. A dead or downed admin is visible to others again.

## Script makers

- **`GetVehiclePedIsIn`, `PlayerPedId` and `GetLocalPlayerServerId`** point at your own player, also when someone with a lower player id is on the server.
- **`IsEntityDead`, `IsPedDeadOrDying`, `IsPedFatallyInjured` and `IsPlayerDead`** work in client scripts. Before, the first call stopped the resource.
- **Lua tick budget.** A client Lua resource can use up to 4 ms in one tick before it is stopped, so one slow frame no longer stops a resource for good.
- **`setTimeout`, `setInterval` and `setImmediate`** for JavaScript resources, and **`os.date` and `os.difftime`** in Lua.
- **Per-event rate limits.** `SetNetEventRateLimit(name, count, windowMs)` caps how often one player can send a network event, for example a purchase. Extra events are dropped before any handler runs, and `onNetEventRateLimited` tells the script.
- **Private player data.** `SetPlayerStatePrivate(player, key)` keeps a key of a player's State Bag on that player's own client only.
- **Async exports across Lua and Node.** Calling a Node export that returns a Promise waits up to 5 ms for the answer, otherwise it returns `nil`; use an event for slow work. A failed export call now names the export and the resource.

## Server owners

- **MySQL and MariaDB.** `database_url` now takes `mysql://` and `mariadb://` next to `postgres://`.
- **Script data in PostgreSQL.** With a database server, the tables and key-value data scripts create are stored there too, so moving a server to another machine keeps them.
- **An invalid `database_url`** is reported instead of quietly falling back to the local file.
- **Connect page.** `connect_page = false` turns the browser connect page on the game port off.
- **Web API for server lists, on by default.** The game port and the asset port answer `/info.json`, `/players.json` and `/dynamic.json` for server lists and status bots. Only public settings are shown, and player names only with `webapi_players_token`. Turn each one off with `webapi_info = false`, `webapi_players = false` or `webapi_dynamic = false`.
- **`server.cfg` by default.** New installs write a commented `server.cfg` instead of `server.toml`. An existing `server.toml` keeps working, and wins when both are present. The setup page, `--init`, starters and recipes edit `server.cfg` in place and keep your comments. `exec <file.cfg>` reads another cfg, and `ensure [folder]` starts every resource in `resources/[folder]`, in the cfg as well as in the server console, RCON and the panel console.
- **Whitelist switch.** `sv_whitelist true|false` in `server.cfg`, the server console, RCON or the panel console turns whitelist-only access on or off while the server runs. It is saved to `server.toml`, or to the `sv_whitelist` line in `server.cfg`, and players already in the server stay.
- **Richer server list entry.** The server now sends its resource list, player count, icon, banner, description and links to the server list, kept up to date within a minute. The resource list is public. Player names are only shown if you set `sv_privacy_player false`. The `sv_privacy` settings need the updated server list to take effect.
- **Faster restarts.** The server keeps the file hashes of its resources in `cache/`, so a restart doesn't read big game files again.
- **Node.js resources.** TypeScript files and `import` work in Node resources, and a Node resource whose script has exited no longer holds up the server.
- **Security.** On Linux, new `server.cfg` and `server.toml` files, databases and backups can be read by their owner only. Behind a trusted reverse proxy, the panel counts wrong logins per visitor instead of locking everyone out (`AMERICASM_WEBPANEL_TRUSTED_PROXIES`). Installing from the Scripts page uses one fixed commit, so files can't change between review and install.
- **Resource monitor** shows the client tick reports from players again.

## Thanks

Thanks to @Dom-in for the pull requests in this release.
