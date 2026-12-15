# Sync gap list for AmericasM 3.0

Compared on 2026-12-14 against dev/3.0 (16b05ae).

Items 1–5 are on `dev/3.0`. Nothing below has been checked in game yet.

## Done on the branch (offline tests pass)

| # | What players see | Status |
|---|---|---|
| 1 | Car damage: doors open or torn off, burst tyres, smashed windows, body, engine and fuel-tank health. Late joiners get it too. | Done. The game client never read or applied this before, though the server and protocol already supported it. |
| 2 | Repairs: a repaired car is fixed on every screen. | Done. Damage the copy has but shouldn't triggers the game's own repair, then any remaining damage goes back on. |
| 3 | Dirt: set by scripts (car wash, mechanic), shown on every copy. | Done on the client side. The game has no known way to read dirt, so only scripts can set it. Server scripts set it with `SetVehicleDirt(netId, 0..15)` (FiveM name `SetVehicleDirtLevel`); the server stores it and sends it to late joiners. |
| 4 | Wrecked cars blow up for everyone, including late joiners (quietly for them). | Done. Small protocol change: all clients need this build. |
| 5 | Burnouts show on other players' screens. | Done. |
| 13 | Fuel level: one tank per car, shared by every client. | Done at script level in the FiveM compat layer: `SetVehicleFuelLevel` and the driver's tank (reported on a change of 0.5% or more, at most once a second) write the car's `entity:custom:fuel` state bag in percent, and every client applies it (waiting until the car is on that client). Not in the vehicle protocol. |

## Still to do, in priority order

| # | Gap | Technique | Size |
|---|---|---|---|
| 6 | **Explosions** (grenades, cars, gas tanks) show only for the player who saw them. **Done on the branch.** | Each game asks every frame whether an explosion is within 250 m, narrows down where by halving boxes to 2 m, and tells the server once. The server checks it came from that player, within 400 m, at most 8 a second, and drops a second report of the same blast within 4 m and 1.5 s. Others play it with fire, sound and shake but no damage. | M |
| 7 | **Headlights and high beams** on the car the local player drives. **Done (3.0.0, `vehicle_lights.rs`).** | The light state still can't be read on this build: no native returns it and the lights component's bits don't follow the headlight button. So the driver's client follows it by input: the headlight control steps normal, off, on, high beam, and client scripts calling SetVehicleLights / SetVehicleFullbeam are noted. The result goes in the existing HEADLIGHTS / HIGHBEAMS vehicle flags; other clients apply it with SET_VEHICLE_LIGHTS and SET_VEHICLE_FULLBEAM. Limits: light changes the game makes on its own are not seen, and the mode starts at Normal when a player takes over a car. | S–M |
| 8 | **Shared NPCs**: each player sees different pedestrians. **Done on the branch, switched off** until the two-client check below passes (start both clients with `AMERICASM_SHARED_NPCS=1` to test). | The nearest 24 on-foot NPCs within 120 m are owned by the game that made them and copied to everyone else. Hits on a copy go to the server and then to the owner, whose game applies the damage. Each game's own crowd is thinned near players so totals stay the same. | L |
| 9 | **Weapons dropped and picked up** between players. **Done on the branch.** | The server keeps the list of weapons on the ground. A player drops their gun on death (or with a key), others see a tag where it lies, and the first to press E within 1.5 m gets it. | M |
| 10 | **Lower relay delay.** Our server sends positions on a 25 Hz tick, which adds 0–40 ms (20 ms on average). **Checked 2026-12-15: not worth doing as written; parked.** | The wait mostly doesn't reach the screen. The server already moves each pose forward to the moment it relays it (`resample_player_state` / `relay_age_ms`) and stamps the packet with that time, and clients draw other players on the server's clock (`sample_at_server_time`) with a fixed delay. So the tick wait turns into up to 40 ms of guessing ahead from velocity, not 40 ms of lag. Relaying each update early would also break things clients rely on: every snapshot carries a tick number, a client drops a second pose for the same player with the same tick (`push_snapshot_at_tick`), the first packet of a tick fixes that tick's time for car poses (`record_tick_time`), and a keepalive between an early packet and the rest of the tick confirms poses the client never got. Even spacing from the tick was added on purpose so a sender's frame rate doesn't beat against relays. What would actually lower what players see is a smaller draw delay, which is item 11. The stress tool measures keepalive round trip only, not relay delay, so there are no before/after numbers; the network bench (item 17 below) would be the tool for it. | — |
| 11 | **Per-player smoothing delay.** We use one render delay for everyone. | Each remote player gets their own delay: 90th percentile of how late their updates arrive, plus one send interval and 10 ms. It rises at 0.15 ms per ms and falls at 0.03 ms per ms. Our own frame hitches over 150 ms don't count. That helps when players have very different pings. | S. Done for remote players (`PeerDelay`, floor 100 ms, cap 200 ms); cars still use the shared clock. |
| 12 | **Damage to parked cars**: only the driver reports damage, so a parked car someone shoots stays whole for others. **Done on the branch.** | The client also reads the cars it owns within 30 m, not just the one it drives. Our server already accepts reports from a car's owner. | S |

## Already covered (quick check; verify in the full sync audit)

Clock and weather, seat requests and jacking, cars handed to a new driver, parked cars staying put, clothes and appearance, emotes, voice, shots played on the shooter's character, pause menu not freezing the world.

## Blocked


Horn: no native for it is known in this game build. That needs reverse engineering first.

Sirens and indicators: sent and shown on other players' cars, but only from what the driver's client can see: `IsVehicleSirenOn` for the siren (script calls to `SetEmergencyVehicleSirenState` as the fallback) and script calls to `SetVehicleIndicatorLights`. The siren and indicator controls are not in our control table, so a player pressing the key with no script involved is not caught for indicators. Argument order of the two setters is taken from the standard natives and not yet checked in game.

## In-game check for 1–5 (two clients)

1. A drives a car into a wall. B sees the same dents, doors and smashed windows within half a second.
2. A shoots out a tyre. B sees it flat.
3. A repairs the car with a script or the mechanic. B sees it whole.
4. C joins late. C sees the same damage.
5. A blows the car up. B sees it explode. C (joining after) sees a burnt wreck with no blast.
6. A does a burnout. B sees the wheels spin and the smoke.
7. Someone gets into B's copy. The doors don't flap.
8. Set dirt from a script (`SetVehicleDirt`). Check that the 0–15 scale looks right.

## In-game check for 6 and 12

9. A throws a grenade or blows up a gas tank. B (within 400 m) sees, hears and feels it once, with no damage from the copy. A doesn't see a second blast.
10. A parks a car and stays near it. B rams or shoots it. Everyone sees the dents.

## In-game check for 16 (named natives)

11. Start a converted FiveM resource that calls named natives, for example `SetEntityVisible(PlayerPedId(), false, false)` then `true`, `IsVehicleTyreBurst(GetVehiclePedIsIn(PlayerPedId(), false), 0, false)` in a car, and `GetActualScreenResolution()`. Each one works, nothing errors, and the game does not crash.

## In-game check for 15 (pma-voice)

12. A and B far apart on the same radio channel in pma-voice. A holds the radio key: B hears A through the radio filter. Players near A also hear A normally. A player far away on no channel hears nothing.
13. A calls B with a phone resource that uses pma-voice calls. Both hear each other at any distance, without the radio filter. Hanging up returns both to proximity voice.
14. pma-voice's talking indicator lights up while A speaks.
15. Radio and call loudness feel right next to normal voice (scripts pass their volume setting, 0.3 for radio by default, straight to the engine).

## In-game check for parked cars (issue #115)

16. A and B walk the same street, starting 200 m apart and closing in. Each parked car A sees, B sees too, in the same spot and model, and the other way round. Keep walking for a minute: no parked car shows on only one screen, and the client logs show `ambient_promote` and sometimes `ambient_unshared_removed`, with no frame rate drop.

## In-game check for large script events

17. With asx-core running, A opens a long bank history and a big inventory, buys a car and withdraws cash. Everything shows complete, A is not disconnected, and the server log has no `reliable queue overflow`, `dropped client script event` or `dropped script events` line.

## In-game check for story switches

18. Server with `[story] disable_cutscenes = false` and `disable_character_switch = false`, client `multiplayer.ini` left as it is. The client log shows `story_switches` with a `0` in those places, and the switch wheel works. Change `disable_character_switch` back to `true` from the admin panel while A is in the game: the wheel goes away without a rejoin.
19. Highlight mode, focus mode and the car controls in multiplayer. The game's main story script gives the player's character its two abilities (0 has a meter, 1 is the one both sticks start) and reads the buttons for them and for the radio wheel. It runs in multiplayer by default behind a guard that drops its own changes to the world: teleports, its scenes, and the game's clock, speed and weather. The script still makes its own character while the world loads, so the client puts the player on the server's spawn when the world is ready (`spawn_put_back`), and undoes any jump after that which neither the client nor a server script made (`story_move_undone`). The scripts it starts (intro, credits, missions) stay off. `AMERICASM_STORY_SCRIPT=off` on a client brings back a game without it, to compare. Every run below must also show a clean arrival: the log has `story_guard hooked=.. ready=true`, `spawn_landing_guard spot=` is there with the server's spawn, `landing_done landed=true put_backs=0`, and there is no `force_teleport` line at all. Send the `story_guard`, `spawn_put_back` and `story_move_undone` lines too: `skip` names a call that was dropped (`skip engine_teleport` and `skip engine_set_position` are moves of the player dropped inside the engine, `skip engine_out_of_vehicle` is the player kept in the seat, and `skip engine_veh_destroy` a shared car the script was not allowed to delete, whichever call asked for them; each carries `via=`, `cmd=` and `ret=` lists that name the caller, and the `story_guard engine` line says whether the four hooks went in; `late=1` on a `skip engine_veh_destroy` line means the game itself tried to delete the shared car within three seconds of the script's try to place the player; only the first four lines of a hook carry the caller lists; `skip network_resurrect_local_player_b` is the script's timed start, about 45 s after the world is ready, dropped whole), `watch` one that ran, `scene dropped` a scene that did not start, a `story_move_undone` line with `held=true` means something still holds the character off its spot, a `long_frame ms=` line marks a frame of 400 ms or more (every run has one or two in its first minute, with or without the story script; one inside a `pace` window lowers that window's percent; `AMERICASM_STALL_WATCH_MS=400` makes the stall watcher write the stuck thread's call chain to `asi-crash.log` for it), and a `story_seat_given_back` line means the script took a seated player out of the car all the same and the client put them back. `AMERICASM_STORY_SCENES=on` lets the script's scenes start and `AMERICASM_STORY_MOVES=log` only logs a jump instead of undoing it, both to compare. `AMERICASM_STORY_GUARD_ALLOW=<names>` lets the named calls through for one run (the engine hooks by their names too, for example `engine_veh_destroy`), to find a dropped call the script cannot do without. Run the scripted checks below with no other test on the same PC or server: a second game, or a test that spawns and removes cars around the client, costs frames and shows up as a low `pace`.
    - Scripted, default server: one hidden client with `AMERICASM_ABILITY_PROBE=highlight-on`. About a minute after the world is ready its log has, in this order, `PASS pace>=90` (the game's clock at rest), `PASS expect active1=1` (a press of both sticks started the ability), `PASS expect active1=1` and `PASS pace>=90` (held on for six seconds, the game does not slow down), then `mark done`. Send the `ability_probe` lines.
    - Scripted, server with `[story] disable_highlight_mode = true`: the same client with `AMERICASM_ABILITY_PROBE=highlight-off`. The log has `story_abilities focus_off=false highlight_off=true` and ends with `PASS never active1=1`.
    - Cost of the story script: run the first check twice, the second time with `AMERICASM_STORY_SCRIPT=off` (the client hands the abilities out itself then, so the verdicts still pass). Compare the `pace` line after `mark clock at rest` in both logs: `percent=` and `frames=` should be within a few percent of each other. `stopped=` and `threads=` count game scripts stopped and started in those five seconds, `scale_min=` is the lowest time scale seen, and the `stopped_by` line names the scripts. `AMERICASM_SCRIPT_PARK=1` holds a stopped script in place instead of ending it, and `AMERICASM_SCRIPT_DENY=<hex list>` refuses to start the listed scripts at all: two things to try against a script that is started over and over.
    - By hand, in a focused window, default server. On foot next to loot or a door: both sticks (or the host's focus key) make them glow, an alarmed door red, and nothing slows down; a second player watching sees the first move at normal speed. In the driver's seat: the headlight key steps through off, on, high beam and normal, and holding the radio wheel button opens the wheel with its stations and its vehicle entries. Five minutes of walking and driving: no intro, credits, mission, phone call, story HUD, autosave or second character shows up.
    - By hand, server with `disable_focus_mode = true` and then with `disable_highlight_mode = true`: say for each what no longer starts, on foot and while aiming a weapon.
    - Other steps can be tried without a new build by setting `AMERICASM_ABILITY_PROBE` to a step list (the top of `crates/americasm-client-asi/src/ability_probe.rs` lists them), for example `AMERICASM_ABILITY_PROBE="wait:30000;n:disabled:p,i1,b1;pad:ls+rs:250;watch:5000;never:active1=1"`. `AMERICASM_ABILITY_PROBE=all` with `AMERICASM_ABILITY_TRACE=car` runs the long list that found all this: every press and call on foot and in a car, with the calls the game's own scripts make.
20. Default server (all three `disable_native_*` switches `false`): Tab opens the game's weapon wheel with your weapons in it, holding the radio wheel button in a car opens the game's radio wheel and its lights, trunk and lock entries work, and the phone opens. Note any that opens empty or not at all.
21. Set `disable_native_weapon_wheel = true` and the same for the radio panel and phone. Tab, the radio wheel button and the phone key no longer open the game's versions, and a script using `GetStorySwitch` (the bundled weapon wheel) opens on Tab instead.

## In-game check for 8 (shared NPCs, two clients)

Start both clients with `AMERICASM_SHARED_NPCS=1`. Without it the feature is off and nothing below applies.

22. A and B stand on the same busy street. Each pedestrian A sees, B sees in the same place, with the same model, walking the same way, feet on the ground on slopes too. The street is about as crowded as it is for one player alone, not twice as full.
23. A shoots a pedestrian that B's game owns (one that was there before A arrived). It reacts and dies on both screens, once. A hits one with a fist: it loses a little health, not a quarter of it per frame.
24. A shoots a pedestrian once. Then B runs it over or it falls or burns. A's log shows no second damage report for it: later damage from something else is not counted as A's.
25. A stands in a crowd of more than 24 pedestrians and walks back and forth for two minutes so pedestrians keep moving in and out of A's nearest 24. On B's screen no pedestrian freezes for good or doubles, also for ones that come back after about 6 seconds.
26. A walks 200 m away and back while B stays. The pedestrians near B keep moving for B the whole time. When A is back there are no doubles.
27. A leaves the server. The pedestrians A's game owned keep walking for B, or disappear if nobody is near them. C joins late and sees the same pedestrians as B.

Still unverified in game for 8: the three crowd density calls, the damaged-by check and its reset, the forced death call, and reading a pedestrian's model and population type. One more thing to watch: when a pedestrian is handed from A to B while A can still see it, A's game keeps its own original next to B's copy. If doubles show up in 25 or 26, that is the cause.

## In-game check for 9 (weapon drops, two clients)

28. A holds a pistol and presses G. The pistol leaves A's hand, the weapon lies at A's feet with a name tag on both screens, and the tag shows `[E]` only for a player within 1.5 m.
29. B walks up and presses E. B gets the pistol with the ammo it had, the weapon and its tag disappear on both screens, and A cannot pick it up any more. A and B pressing E at the same moment: exactly one of them gets it.
30. A presses G twice fast, and in another try presses G and dies right after (server with `drop_weapon_on_death = true`). One gun lies on the ground each time, never two.
31. B sits in a car next to a dropped gun. The tag shows no `[E]`, E does nothing for the gun, and after getting out B can pick it up.
32. C joins late and sees the guns that are on the ground. An unclaimed gun disappears for everyone after `weapon_drop_expiry_secs`.
33. Tag text is readable and not cut off at 1080p and 4K, and the weapon sits on the ground, not in it or above it.

## In-game check for remote cars that kept being rebuilt

In one run a player's position was thrown between two places 790 m apart about 7 times a second (the server putting the player back, something in the game moving the player away again). The game created the parked server cars at one end and removed them 50 to 100 ms later, 293 times in 19 s.

34. A stands next to two parked server cars. Teleport A 800 m away and straight back five times within a few seconds (an admin teleport loop, or the same run as before). On A's screen the two cars never blink. In A's `americasm.log` no `remote_veh_despawn ... reason=out_of_range` line has an `age_ms` under 1500, and there is no `remote_veh_spawn` for those two cars during the loop.
35. A teleports 800 m away and stays. The cars near the old spot are removed once, about 1.5 s later. The cars at the new spot appear within about a second of arriving.
36. A stands still and a script spawns a car next to A. It appears as fast as before, with no added wait.

## Launcher check for the 3.0 patch notes

20. Start the 3.0 launcher with no `news-cache.json` and no network. Home shows the offline notes with AmericasM 3.0 first, its three sections (What's New, Improvements, Fixes) read in full in the reader, and no text is cut off or overlaps at 100% and 150% Windows scaling.
21. With the network on, once the website serves the new `news.json`, the badge changes to Live and the 3.0 card is first. 2.0 is still one tab over.

## Beyond sync

| # | Gap | Technique | Status |
|---|---|---|---|
| 13 | FiveM `explosionEvent(sender, ev)` server hook, cancellable. | Explosions now pass through the server, so scripts can see and veto them. | Done on the branch. |
| 14 | FiveM `weaponDamageEvent(sender, data)` server hook. | Every validated hit also goes to it after `OnWeaponDamage`; CancelEvent in either cancels. | Done on the branch. |
| 15 | pma-voice runs unchanged. | The compat layer gives scripts the Mumble voice functions. Voice targets go to the server, which sends the speaker's voice to those players at any distance, but only those in the speaker's own routing bucket. Volume overrides and submixes become direct listening in the voice engine, with the radio filter for radio submixes. Talking state comes from the client. Channels, listened channels and proximity need nothing, because our server routes by distance and bucket. pma-voice's `/muteply` (a JavaScript file) does not run. | Done. Needs the in-game check (steps 12–15). |
| 16 | Client scripts can call about 2,100 game natives by FiveM-style name. | A generated table of names, hashes and argument types for this game build (`tools/gen_named_natives.py`), turned into globals by the compat layer. Hand-written shims and AmericasM functions keep their names. Entity arguments work for handles natives return, the local player and the car they are in. | Done (credited in THIRD_PARTY_NOTICES.md). Needs an in-game check. |
| 17 | A network bench: N simulated players over lan/good/bad/awful network profiles, reporting what players would see (position error, late frames), with a fixed seed so two options can be compared. | Runs the real server with no socket and protocol clients on a simulated network. | Queued; useful for checking 10 and 11. |
