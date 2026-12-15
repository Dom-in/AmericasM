# AmericasM 3.1

3.1 is a free update. Players update on their own the next time they start AmericasM. 3.1 servers still accept 3.0.0, 2.0.x and 1.1.x clients.

## Players

- **Launcher on its own.** AmericasM opens the launcher first and starts the game only when you join a server, so the game no longer loads just to show the server list.
- **Sharper launcher text** with a new font, a friendly greeting and cleaner buttons, in the launcher and in the game's menus.
- **Copy join link.** The server page in the launcher has a Copy join link button that gives you an `americasm://` link to share.
- **Motel rooms and other story-locked doors open.** Doors the story keeps shut, such as the Starlet Motel rooms, can be opened in multiplayer. Server owners can keep them shut with `disable_open_interiors = true` under `[story]`.
- **Invisible players fixed.** A player whose nametag you could see without a body, or whose car drove with an empty driver's seat, now shows up.
- **Crowds.** In a crowd, the players around you no longer pop in and out.
- **Spawning.** You no longer fall through the ground or walk off and die right after loading in: the spawn holds until the ground under you has loaded.
- **Car damage.** A lightly dented car no longer catches fire and blows up on other players' screens, killing its passengers.
- **Stuck after dying at the spawn.** A story character no longer stands on the spawn point, so you no longer land on it, get the wasted screen and stay stuck on the ground.
- **Crash after joining.** A crash a few seconds after your character loads in is fixed.
- **Cars at rest.** A car standing still with someone inside no longer jitters on other screens, and parked cars stay put.
- **Shared street cars.** A street car that becomes a server car opens normally unless a script locked it.
- **Server loading screens.** Servers can show their own loading screen while the world and your spawn load.
- **Downloads stay.** Server files you already downloaded stay cached between joins, so rejoining is quick.
- **Earrings and piercings** in the Creator's Accessory slot.
- **Large script uploads.** A client script that sends a large value in parts no longer loses parts or disconnects you.
- **Install folder.** Installing into a new folder now moves your Play shortcut and join links there, and updates no longer move them back to an older AmericasM folder.

## Script makers

- **Node.js for server JavaScript (opt-in).** Resources listed in `allow_node_resources` run their server `.js`, `.mjs` and `.cjs` files on Node.js 22 or newer, with npm packages and the familiar `on`, `onNet`, `emit`, `emitNet`, `exports`, `setTick` and `source`. Other JavaScript resources stay on the sandboxed runtime.
- **Editor types.** Type stubs for all 2,111 named client natives and typed handlers for the 26 built-in events in Lua and TypeScript, plus a VS Code extension that sets them up for you.
- **Readable script errors.** Errors name the file and line and give a hint on the usual cause, for Lua, JavaScript and C#.
- **Coming from FiveM.** A new guide, MIGRATING_FROM_FIVEM.md, covers languages, server.cfg, the panel, natives, editor setup and what is not supported.

## Server owners

- **Recipes.** One click in the panel turns a server into a ready roleplay (ASX), freeroam or race server. Your name, ports and admins are kept, and the old config is saved as `server.toml.before-recipe`.
- **Reload on save.** With `hot_reload`, the `--dev` flag or the Reload on save switch in the panel, a running resource restarts by itself shortly after you save one of its files.
- **Install from the Scripts page.** Search americasm.tech/scripts from the panel, look at the repository and its files, and install in one step.
- **Restaurant food and camping props** for ASX servers: food with a shelf life that goes off, and chairs, lamps, tents and plants players can place and pick up.
- **Listed by default.** New servers now show up on the server list (`visibility = "public"`). Set `visibility = "private"` under `[visibility]` to keep a server off the list. Existing server.toml files keep their setting.
- **Server list.** Servers that listen on every address (the default `bind`) without `public_endpoint` now show up on the server list.
- **`americasm-server --check-config` and `--version`.** Check a config without starting the server.
- **`--json` for `americasm-cli validate`, `asset-check` and `doctor`**, for CI pipelines.
- **Discord Rich Presence natives** for client scripts, and more server car, seat and health natives and client fades for converted resources.
- **Fuel and number plate natives** for client scripts and converted resources.
- **Voice.** Voice targets stay inside the speaker's instance, and voice routing does less work per listener.
- **Fixes and speed-ups.** An HTTP response from an allowed host can no longer crash a resource's web requests, fewer bytes are re-encoded per player each tick, and typed network events cost less when no script listens for them. The stress tool judges movement by the time between samples.

## Thanks

Thanks to @Dom-in and @alecspw for their pull requests in this release.
