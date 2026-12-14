# ASX in-game pass

This page covers the in-game check for the ASX roleplay framework: how to run it, what each step proves, and the known issues. The check is `asx-livecheck`, a development-only resource. It plays one character through the whole roleplay flow over the real client-to-server path, then reconnects and confirms everything was saved.

## What to merge

| | |
|---|---|
| Branch | The ASX working branch named in the handoff (local only, not pushed) |
| Base | `ag/v3-0-unified` at `a886791` |
| Paths | `resources/asx-*`, `templates/asx-rp-starter/`, `docs/ASX_*.md` |
| Run script | `templates/asx-rp-starter/livecheck/run-livecheck.ps1` (plus `Hide.cs` beside it) |

## Setting up the test server

1. Copy `templates/asx-rp-starter/server.toml` into a test folder as `<stage>\server\server.toml`.
2. Point `resources_dir` at the checkout's `resources` folder.
3. Add `"asx-livecheck"` as the last entry of `enabled_resources`.
4. Add the switch that turns the check on. Never set it on a live server.

   ```toml
   [convars]
   asx_livecheck = "1"
   ```

5. Bind everything to `127.0.0.1`. These are the ports:

   | Port | Use |
   |---|---|
   | 30210 | Game traffic |
   | 30211 | Remote console |
   | 30212 | Downloads |
   | 30213 | Admin API |
   | 40210 | Web panel |

6. Handle the character creator. A new identity opens the platform character creator, and a script cannot press its "Create and enter world" button. While the creator is open, it covers every ASX screen and keeps the player on its rooftop stage. Pick one:
   - remove `"americasm-character-creator"` from `enabled_resources` for the scripted run; or
   - click "Create and enter world" once when it appears.

   The ASX side of that handoff (`asx-identity` calling `BeginCreator`) still needs that one manual click to be seen working.

`ac_teleport = "snapback"` stays on. The check moves the player with server teleports, so `ImpossibleSpeed` and `Teleport ... Snapback` warnings in the server log are expected during the run.

## Running it

The script needs PowerShell 7. Windows PowerShell 5 writes UTF-16 logs, and its audio mute silently did nothing in run 4.

```powershell
pwsh -File templates\asx-rp-starter\livecheck\run-livecheck.ps1 -Stage <stage> -ServerExe <americasm-server.exe> -GameHost <host exe> -GameExe <game exe> -Minutes 14
```

`-LockFile` and `-Holder` are optional. When given, the script refuses to start unless that lock file names that holder.

What the script does:

- **Fresh database:** it moves the previous one to `<stage>\server\db-before-<time>`.
- **Server:** it starts the server hidden at AboveNormal priority and waits for `schema ready`.
- **Game client:** it starts one client at BelowNormal priority with these settings:
  - `AMERICASM_SERVER=127.0.0.1:30210`;
  - window 1280x720, placed at -32000,-32000;
  - window marked no-activate, so it never takes focus.

  The script checks this on every pass. If the window is visible or focused twice, it aborts.
- **Mute:** it mutes the game's audio sessions and sets their volume to 0. If the game is not confirmed muted within 2 minutes of a client start, the run stops with `ABORT` and exit code 2.
- **Heartbeat:** every 15 s it appends a server line to `alive.log`: CPU seconds, thread count, and the time of the last server output.
- **Captures:** for each `SCREEN <name>` line it asks the client for a capture, saved as `<name>.bmp`.
- **Reconnect:** after `DONE phase=1` it stops the client, starts it again and waits for `DONE phase=2`.
- **Clean-up:** it stops each process tree it started, including the first client of the reconnect check, waits up to 15 s for each process to exit, and logs `left running: 0`.

Output goes to `<stage>\runs\run-<time>\`: `run.log`, `alive.log`, `server.out.log`, `server.err.log` and the captures. All check lines also appear in the server log as `[asx-livecheck] player N | ...`.

## The flow and what PASS looks like

The check uses the character "Avery Stone". Every step logs `PASS <name>` or `FAIL <name> | <reason>`. When a request gets no reply at all, it also logs `NOREPLY <request> | <engine reason>`. Lines reach the server in batches about once a second, so they can show up to a second late.

**Phase 1: new character** (screens: `select`, `identity`, `shop`, `inventory`, `bank`, `bills`, `company`, `dealer`, `garage`, `trunk`, `homes`, `home-storage`)

| # | Step | Passes when |
|---|---|---|
| 1 | create character | Identity form accepted; logs the new citizen id |
| 2 | place character | Spawned at the first spawn point |
| 3 | character loaded | Client has the character data |
| 4 | prep money and boss rank | Test money and police rank 4 set (so boss screens have content) |
| 5 | shop buy 3 water | Bought at Downtown market with cash |
| 6 | water in pockets | Pockets hold 3 water |
| 7 | water to hotbar slot 1 | Moved to slot 1 (skipped when already there) |
| 8 | drink from hotbar slot 1 | The slot-1 key request uses the water; "You drink the water." shows |
| 9 | one bottle used | 2 water left |
| 10 | bank deposit 100 | Deposit at Harbor Central |
| 11 | bank withdraw 50 | Withdrawal at Harbor Central |
| 12 | buy a motorcycle | Dealer sells a Sanchez from bank money and returns its plate |
| 13 | take the motorcycle out | Garage spawns it |
| 14 | unlock it | Owned vehicles arrive locked; this unlocks it |
| 15 | open the trunk | The trunk of the nearby unlocked bike opens (key `K` in play) |
| 16 | one water into the trunk | A move into `trunk:<plate>` succeeds |
| 17 | lock it | Bike locks |
| 18 | locked trunk stays shut | Opening the trunk is refused |
| 19 | park it again | Garage stores it |
| 20 | buy apartment 101 | Harbor Plaza unit bought |
| 21 | open home storage | Storage container opens |
| 22 | start deliveries | Delivery shift starts |
| 23 | deliver to … | First drop-off paid |
| 24 | state remembered for the reconnect | The server records cash, bank, job, pocket water, trunk water, cars and homes (`REMEMBER ...` line) |

Phase 1 ends with `DONE phase=1 passed=N failed=M`. The expected result is `failed=0`.

**Phase 2: after the client restart** (screens: `select-again`, `inventory-again`)

| # | Step | Passes when |
|---|---|---|
| 25 | character still listed | Avery Stone is on the character list |
| 26 | pick the character again | Selection accepted |
| 27 | character loaded again | Client has the character data |
| 28 | money, job, items, trunk, car and home kept | The server compares with phase 1 and finds no difference. On a difference it logs `RECALL ...` and the changed fields. |

Phase 2 ends with `DONE phase=2 passed=4 failed=0`.

## Results so far

### Combined pass (2026-12-14 17:41 UTC)

| Phase | Result |
|---|---|
| Phase 1 | 15 passed, 8 failed |
| Phase 2 (reconnect) | 4 of 4 passed |
| Stability | no freeze: the heartbeat moved all run and nothing was quarantined |

**What caused the 8 failures:**
- **Split replies were lost.** The bank withdrawal and the motorcycle purchase both ended in `NOREPLY ... the reply did not arrive in full`. Their parts were pushed to the client as events and never arrived. Six vehicle steps followed from the failed purchase.
- **Fixed in `bf9eafeb`:** the client now fetches each part with an ordinary request, the same path every small reply takes in the game. Why the pushed events were lost is still open: the client logs of that run were overwritten.

**Script problems in that pass, all fixed:**
- **Mute:** the audio helper threw on every call, so the game was never confirmed muted (`840f001f`).
- **Clean-up:** both clients were left running (`840f001f`).
- **Request rate:** the check's chatty logging hit the server's request rate limit. Lines are now batched (`3b195780`).

### Run 4 (2026-12-14 13:42 UTC)

| Phase | Result |
|---|---|
| Phase 1 | 16 passed, 7 failed, all from the dealer reply going over the 900-byte limit |
| Phase 2 (reconnect) | 4 of 4 passed: money, job, items, car and home kept |

The fixes after the combined pass have passed the headless suites but have not been seen in a game yet.

## Known issues

**One slow request disables a whole resource.**
- Each server request (`lib.callback.register`) must finish in 2 ms. One overrun quarantines the whole resource until restart (`dispatch_server_callback` in `crates/americasm-script-lua`).
- In run 3, `asx-multichar` was quarantined at 12:06:03: its list request reads the database while the loading game starved the CPU.
- In run 2, `americasm-queue` (17 ms), `americasm-resmon` (33 ms) and `americasm-death-respawn` were quarantined the same way.
- Mitigation in the script: the server runs AboveNormal and the game BelowNormal. ASX also registers each trunk only once per server run.
- 3.0.0 reports "a single slow moment no longer kills a script". If that change is on the combined branch, this risk drops. Run 4, at the priorities above, had no quarantine.

**`os.date` does not exist in the scripting sandbox.**
- The sandbox's `os` table has `time` and `clock` only.
- `asx-core/shared/validate.lua` now works out the date from `os.time()` (`477817f`).
- `asx-livecheck` crashed on `os.date` in run 3 before that fix.

**Run 3 stall at 12:08 UTC.**
- What happened: server output stopped at 12:07:55, and the client timed out at 12:08:15. Run 2's output also stopped around 11:29, before the 11:33 stop.
- What was ruled out: the Windows Application log has no crash entry.
- What is still unknown: whether the process was alive and stuck, or just silent. Run 3 had no heartbeat. Run 4 had one (`alive.log`) and its server stayed responsive through the whole run.
- What to look for if it recurs: `last_output` stops moving while `cpu=` keeps rising means a busy loop; `cpu=` also flat means a stall or deadlock.

**Harness limits (not game bugs).**
- The headless test runner does not enforce the 900-byte limit.
- It has a client only for the first connected player.
- It delivered pushed parts, which the game did not, so headless tests alone could not catch that failure.
- `big_replies.test.lua` covers the client fetching the parts end to end and checks that nothing is pushed as an event. The other suites read split values from a short server-side record (`AsxWirePeek`).
