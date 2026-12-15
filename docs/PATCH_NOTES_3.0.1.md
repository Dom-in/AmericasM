# AmericasM 3.0.1

3.0.1 is a free update for 3.0.0. Players update on their own the next time they start AmericasM. 3.0.1 servers still accept 3.0.0, 2.0.x and 1.1.x clients.

## Players

- **Launcher on its own.** AmericasM opens the launcher first and starts the game only when you join a server, so the game no longer loads just to show the server list.
- **Sharper launcher text** with a new font, a friendly greeting and cleaner buttons, in the launcher and in the game's menus.
- **Copy join link.** The server page in the launcher has a Copy join link button that gives you an `americasm://` link to share.
- **Motel rooms and other story-locked doors open.** Doors the story keeps shut, such as the Starlet Motel rooms, can be opened in multiplayer. Server owners can keep them shut with `disable_open_interiors = true` under `[story]`.
- **Invisible players fixed.** A player whose nametag you could see without a body, or whose car drove with an empty driver's seat, now shows up.
- **Crowds.** In a crowd, the players around you no longer pop in and out.
- **Install folder.** Installing into a new folder now moves your Play shortcut and join links there, and updates no longer move them back to an older AmericasM folder.

## Server owners

- **Restaurant food and camping props** for ASX servers: food with a shelf life that goes off, and chairs, lamps, tents and plants players can place and pick up.
- **Server list.** Servers that listen on every address (the default `bind`) without `public_endpoint` now show up on the server list.
- **`americasm-server --check-config` and `--version`.** Check a config without starting the server.
- **`--json` for `americasm-cli validate`, `asset-check` and `doctor`**, for CI pipelines.
- **Discord Rich Presence natives** for client scripts, and more server car, seat and health natives and client fades for converted resources.
- **Voice.** Voice targets stay inside the speaker's instance, and voice routing does less work per listener.
- **Fixes and speed-ups.** An HTTP response from an allowed host can no longer crash a resource's web requests, fewer bytes are re-encoded per player each tick, and typed network events cost less when no script listens for them. The stress tool judges movement by the time between samples.

## Thanks

Thanks to @Dom-in and @alecspw for their pull requests in this release.
