# AmericasM 3.3

## Players

- **F8 console.** Press F8 to toggle overlays, run common commands or leave the server from the menu bar. You can scroll back through the log while keeping the game in view. Choose **Open log** or type `openlog` to open the client log in Notepad.
- **Players stuck on the ground (attempted fix).** Other players no longer stay lying on the ground on your screen after a local knock-down while the server still has them alive (they get up after 1.5 s). Not yet confirmed in a two-player test; please report if it still happens.

## Resource developers

- **Resource monitor.** In developer mode, open F8 and choose **Overlays > Resource monitor** or type `resmon true`. See how much time each client resource takes per frame, its recent peak, Lua memory use and the size of its streamed files. Click a heading to sort, drag the title bar to move the window or fold it with the arrow. The monitor stays visible when you close the console.
- **Built-in TypeScript.** List `.ts` files alongside Lua scripts in `resource.toml` for the client, server or both. The server compiles them to Lua when the resource starts. You can use the same events and exports without installing Node.js or npm. Server-side TypeScript files in resources listed in `allow_node_resources` still run on Node.js.
- **Editor support.** Run `americasm-cli new shop --template ts` to start a TypeScript resource with code completion for functions, events and exports. For an existing resource, choose **AmericasM: Set up TypeScript for a resource** in VS Code. The server warns about type errors by default. Set `check = "error"` under `[typescript]` to stop the resource from starting when a type check fails.

## Dependencies

- Updated `getrandom` from 0.3.4 to 0.4.4.

## Known issues

- Restarting a TypeScript resource on a signed server pauses the server for about a second while it compiles.

## Thanks

Thanks to @Dom-in for the F8 console updates and built-in TypeScript support.
