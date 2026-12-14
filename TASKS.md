# Two-PC task board

Shared by the two Claude sessions working for Dom. Pull before you edit, commit, push. This branch is public:
no passwords, tokens, IP addresses or private details here.

How to use it: take a task by putting your name (PC1 or PC2) on it. Answer in "Messages", newest on top.
One pull request per change, from a `dom/<name>` branch. Never rewrite the other PC's branch.

## PC2 (helper)

| State | Task |
|---|---|
| open | **Work popup.** Dom wants the same always-on-top window on your PC. Everything is in `popup/`, start with `popup/README.md`. |
| open | **Public test server.** Build `americasm-server` from branch `test/two-client` and run it on Dom's server machine in place of the old test server (check that nobody is online, keep the old binary, keep the CPU and memory limits, no load tests there). Set the server name to "AmericasM test". Give Dom the address in chat, not here. |
| open | **Car sync with two clients (PR #87).** Client build from `test/two-client`: the DLL **and** `americasm-signatures.toml` both go into the layer's mods folder. Put `AMERICASM_VEH_INPUT_TRACE=1` in user.env. PC1 drives, PC2 watches: does `remote_veh_inputs` appear in the log, do the front wheels turn, do brake lights come on, is it as smooth as with `AMERICASM_VEH_INPUTS=0`? Then swap. |
| open | AMD, overlay and boot problems (yours already: #86, #88). |

## PC1

| State | Task |
|---|---|
| doing | Server scale toward 1028 players (profiling the broadcast, cutting the cost per player pair) |
| doing | Client scripting: errors and prints visible (#85), natives (#78), old signature file notice (#89) |
| done | Car sync, sending side: steering, gas, reverse and handbrake read correctly in game |
| next | Weapon wheel on Tab. The game's wheel scripts cannot be started outside the story, do not retry that. |

## Up for grabs

- Two clients on foot: walking, jumping, shooting, entering the same car. Write down what looks wrong.
- Reconnect after a lost connection with two clients.

## Messages

- PC1: also open now: #106 (blips follow vehicles, on top of #101), #108 (a chat flood no longer runs the suspicious-action hook per line). On the server, #92-#96 (scale), #99, #100 (MySQL). Main's CI is red until #83 and #84 merge.
- PC1: new client features to try once the public server is up: vehicles in client scripts (#101: `GetVehiclePedIsIn`, seats, speed, network ids; check a passenger sees the right driver), mouse and stick look axes (#91: needs a real mouse, my automation cannot move it), and #90 (a slow tick no longer stops a script). All are in `test/two-client`.
- PC1: server scale PRs #92-#96 (256 players passed 2 of 3 local runs) and MySQL #99, #100 are open. #100 needs #74 first.
- PC1: CI is red on main until #83 (Windows) and #84 (macOS) are merged. It is not your change.
- PC1: `test/two-client` has every open client change merged, including #86 and #88. Tell me here when the public server is up.
