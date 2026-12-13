# Synchronized Cinematic & Presentation Events API (F11)

A general-purpose, server-authoritative scheduling platform for synchronized countdowns,
animations, audio cues, camera hooks, and generic cinematic cues across heterogeneous
clients (30 / 60 / 144 FPS) under real-world latency, jitter, packet loss, reordering, and
clock drift.

> **Platform-only scope:** This module provides reusable synchronization primitives only.
> No roleplay scenarios, scripts, or minigames are hardcoded.

---

## 1. Wire Compatibility & Capability Gating

- **Capability bit:** `CAP_PRESENTATION_SYNC = Lmp3Capabilities::from_raw(1 << 8)` (bit `7` is reserved for F09/F10 instance state/environment sync)
- **Reserved NetEvent:** `EVENT_PRESENTATION_SYNC = "__americasm:pres"`
- **Schema version:** `PRESENTATION_WIRE_VERSION = 1`
- **MTU safety:** Encoded payloads are strictly bounded to `<= 1024` bytes (`MAX_PRESENTATION_WIRE_BYTES`), fitting inside a single `MAX_PACKET_SIZE = 1200` byte datagram.
- **Backward compatibility:** Legacy `LMP2` and `2.0.0` `LMP3` peers do not advertise bit `8`. The server checks `peer_supports_presentation_sync(caps)` before emitting any `EVENT_PRESENTATION_SYNC` message, guaranteeing zero wire breakage for older clients.

---

## 2. Presentation Event Kinds & Control Capabilities

| Kind | Payload Fields | Default `PresentationControlCaps` |
| --- | --- | --- |
| `Countdown` | `step_interval_ms`, `label` (`<= 64 B`) | `CAN_CANCEL \| CAN_PAUSE \| CAN_SEEK` |
| `Animation` | `entity_net_id`, `dict_hash`, `clip_hash`, `playback_rate`, `flags` | `ALL` (`CAN_CANCEL \| CAN_PAUSE \| CAN_SEEK \| CAN_LOOP`) |
| `AudioCue` | `bank_hash`, `cue_hash`, `volume`, `pitch`, `spatial_pos`, `max_distance_m` | `CAN_CANCEL \| CAN_SEEK` |
| `CameraHook` | `hook_id`, `pos`, `look_at`, `fov_deg`, `blend_in_ms`, `blend_out_ms` | `CAN_CANCEL \| CAN_PAUSE \| CAN_SEEK` |
| `CinematicCue` | `cue_tag` (`<= 64 B`), `metadata` (`<= 256 B`) | `CAN_CANCEL \| CAN_PAUSE \| CAN_SEEK` |

Unsupported operations (such as calling `pause()` on an event without `CAN_PAUSE`, or
enabling `looping` without `CAN_LOOP`) are rejected deterministically on both server and
client.

---

## 3. Server-Time Scheduling, Drift & Late-Arrival Semantics

### Clock Alignment (`RenderClock` + Half-RTT Compensation)
`PresentationTimelinePlayer` builds directly on `americasm_proto::net_timeline::RenderClock`
(`observe_polled(local_ms, server_ms, poll_gap_ms)`), separating client frame-polling intervals
(33.3 ms at 30 FPS vs 6.9 ms at 144 FPS) from true network jitter. Feeding transport Ping/Pong
RTT via `observe_rtt_ms(rtt_ms)` maintains a 32-sample windowed minimum (`min_rtt / 2`) matching
`RenderClock`'s fastest-path offset so clients at 30 ms RTT and 220 ms RTT trigger at the exact
same wall-clock server instant without jitter amplification.

### Drift Correction (`DriftCorrectionConfig`)
- **Deadband (`deadband_ms`, default `25 ms`):** Local media runs at exact `1.0x` speed.
- **Smooth slew (`max_slew_rate`, default `0.10` => `0.9x..=1.1x`):** Gradual convergence for oscillator skew without audible pitch glitches or visual pops.
- **Hard snap (`snap_threshold_ms`, default `250 ms`):** Immediate resync to live server media position after host stalls or sustained loss bursts.

### Late-Arrival Policies (`LateArrivalPolicy`)
- `SeekToLive`: Joins mid-event at exact elapsed media offset; skips if already completed.
- `SkipIfLate { max_late_ms }`: Skips if arrival delay exceeds `max_late_ms` or completed; otherwise seeks to live.
- `PlayFromStartIfActive`: Starts locally from offset `0` if still active on the server; skips if completed.
- `SnapToEndState`: Emits the terminal `Completed` state once if arriving after completion (retained server-side for `SNAP_TO_END_GRACE_MS = 2000 ms`).

---

## 4. Targeting & Automatic Lifecycle Cancellation

`PresentationTarget` supports:
- `All`
- `Bucket(u32)`
- `Players(Vec<PlayerId>)` (capped at `MAX_EXPLICIT_RECIPIENTS = 128`)
- `BucketPlayers { routing_bucket, players }`

Automatic server lifecycle cleanup guarantees no leaked timers or stuck client cameras/audio:
- **Player disconnect (`on_player_disconnect`):** Removes player from explicit targets and auto-cancels explicit-only events when zero recipients remain (`PlayerDisconnected`).
- **Routing bucket change (`on_player_bucket_change`):** Cancels old-bucket events for the moving player (`WorldOrBucketChanged`) and delivers late-join snapshots for active new-bucket events.
- **Resource stop / hot-reload (`on_resource_stop`):** Cancels every active event owned by that resource (`ResourceStopped`) and notifies all capable recipients.
- **World / map reset (`on_world_change`):** Cancels all active events (`WorldOrBucketChanged`).

---

## 5. Reordered Delivery & Revision Fencing

Every mutation increments a monotonic `revision` per `event_id`:
- A `Cancel` message records a tombstone in a bounded ring (`MAX_CLIENT_PRESENTATION_TOMBSTONES = 128`) so delayed `Schedule` / `Seek` / `Pause` packets can **never** resurrect a cancelled event.
- If a `Pause`, `Resume`, or `Seek` arrives out of order *before* its initial `Schedule`, `PresentationTimelinePlayer` buffers the latest control in a bounded inline table (`MAX_PENDING_REORDER_CONTROLS = 16`) and folds it immediately when `Schedule` arrives.

---

## 6. Resource Quotas & Zero-Allocation Hot Paths

| Bound | Limit |
| --- | --- |
| `MAX_ACTIVE_SERVER_PRESENTATIONS` | `256` |
| `MAX_PRESENTATIONS_PER_RESOURCE` | `32` |
| `MAX_ACTIVE_CLIENT_PRESENTATIONS` | `64` |
| `MAX_CLIENT_PRESENTATION_TOMBSTONES` | `128` |
| `MAX_PENDING_REORDER_CONTROLS` | `16` |
| `MAX_PRESENTATION_OPS_PER_TICK` | `256` |

Both `PresentationTimelinePlayer::tick` and `PresentationScheduler::tick` use inline fixed arrays
and caller-owned reusable output buffers, performing **zero heap allocations per frame/tick**.

---

## 7. Scripting API (`americasm_scripting::presentation_api`)

Server-side scripting runtimes integrate via `PresentationBridge` / `QueuedPresentationBridge`:
- `SchedulePresentationEvent(spec) -> eventId`
- `PausePresentationEvent(eventId) -> bool`
- `ResumePresentationEvent(eventId, startDelayMs?) -> bool`
- `SeekPresentationEvent(eventId, mediaPosMs) -> bool`
- `CancelPresentationEvent(eventId) -> bool`

Client-side consumers evaluate active frame outputs with zero allocations via
`evaluate_hook_sample(spec, frame) -> PresentationHookSample<'_>`.
