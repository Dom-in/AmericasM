//! Network bench: N players behind lan / good / bad / awful links, measured the way a player
//! would see them (item 17 in `docs/SYNC_GAP_LIST.md`).
//!
//! Every player is a real `ClientTransport` talking to a real `Server` over loopback UDP. Each
//! client socket runs the seeded impairment from `americasm_proto::impair` in both directions,
//! so one seed gives the same loss, delay, reorder and duplicate draws on every run. Players walk
//! or run on circles around the origin. A few of them are also observers: at 60 FPS they sample
//! every remote player the way the game client does, and the bench compares what they would draw
//! with where that player really was.
//!
//! Reported per profile:
//! - latency: how far behind its real position a remote player is drawn (ms);
//! - smoothing error: how far the drawn position strays from the real path played back with that
//!   delay, so a steady delay costs nothing and every hitch, snap or wobble does (cm);
//! - late frames: frames where the buffer ran dry and the remote was extrapolated;
//! - bandwidth: what the server sends each player (kbit/s).
//!
//! The `mixed` profile gives player `i` link `i % 4` (so the first four observers get one link
//! each), with results also split by the observer's and the remote player's link, to show how
//! players on good links fare next to players on bad ones.
//!
//! The bench runs in real time, because the transport reads the wall clock, so two runs of the
//! same build still differ by a little scheduling noise. Compare builds with the same settings on
//! an idle machine, preferably with `AM_NETBENCH_REPEAT=3` or more, and compare the medians.
//!
//! Run it in release, because a debug build is too slow for 32 or more players:
//!
//! ```text
//! cargo test --release -p americasm-server --test net_bench -- --ignored --nocapture
//! ```
//!
//! Settings (environment variables, all optional):
//!
//! | Variable | Default | Meaning |
//! |---|---|---|
//! | `AM_NETBENCH_PLAYERS` | 16 | players per run |
//! | `AM_NETBENCH_PROFILES` | `lan,good,bad,awful,mixed` | profiles to run, in order |
//! | `AM_NETBENCH_SEED` | 1 | network seed |
//! | `AM_NETBENCH_SECS` | 10 | measured seconds per run, after a 3 s warm-up |
//! | `AM_NETBENCH_OBSERVERS` | 4 | players that also measure |
//! | `AM_NETBENCH_REPEAT` | 1 | runs per profile |
//! | `AM_NETBENCH_HITCHES` | 0 | 1 = each sender skips 120 ms of updates every 2.3–3.2 s, like a game hitch |
//! | `AM_NETBENCH_JSON` | unset | also write one JSON object per run to this file |

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::str::FromStr;
use std::thread;
use std::time::{Duration, Instant};

use americasm_proto::{
    ClientTransport, ConnectionStatus, Lmp3Capabilities, NetImpairmentConfig, PlayerId, PlayerState,
};
use americasm_server::{RateLimitPolicy, Server, ServerConfig};

const WARMUP: Duration = Duration::from_secs(3);
const OBSERVER_FRAME: Duration = Duration::from_micros(16_667);
const HITCH: Duration = Duration::from_millis(120);

// ---------------------------------------------------------------------------------------------
// Links and profiles
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Link {
    name: &'static str,
    /// Round trip between a player and the server. Each direction gets half.
    rtt_ms: u32,
    /// One-way delay varies by up to this much either way.
    jitter_ms: u32,
    loss_pct: f32,
    reorder_pct: f32,
    duplicate_pct: f32,
}

const LINKS: [Link; 4] = [
    Link {
        name: "lan",
        rtt_ms: 2,
        jitter_ms: 1,
        loss_pct: 0.0,
        reorder_pct: 0.0,
        duplicate_pct: 0.0,
    },
    Link {
        name: "good",
        rtt_ms: 60,
        jitter_ms: 8,
        loss_pct: 0.5,
        reorder_pct: 0.0,
        duplicate_pct: 0.0,
    },
    Link {
        name: "bad",
        rtt_ms: 150,
        jitter_ms: 30,
        loss_pct: 3.0,
        reorder_pct: 2.0,
        duplicate_pct: 0.5,
    },
    Link {
        name: "awful",
        rtt_ms: 300,
        jitter_ms: 80,
        loss_pct: 8.0,
        reorder_pct: 5.0,
        duplicate_pct: 1.0,
    },
];

impl Link {
    fn impairment(self, seed: u64) -> NetImpairmentConfig {
        NetImpairmentConfig {
            loss_pct: self.loss_pct,
            rtt_ms: self.rtt_ms,
            jitter_ms: self.jitter_ms,
            reorder_pct: self.reorder_pct,
            duplicate_pct: self.duplicate_pct,
            seed,
            ..NetImpairmentConfig::default()
        }
    }
}

/// A run's network: every player on one link, or `mixed`, where player `i` gets link `i % 4`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Profile {
    Uniform(Link),
    Mixed,
}

impl Profile {
    fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("mixed") {
            return Some(Self::Mixed);
        }
        LINKS
            .iter()
            .find(|l| l.name.eq_ignore_ascii_case(name))
            .map(|&l| Self::Uniform(l))
    }

    fn name(self) -> &'static str {
        match self {
            Self::Uniform(l) => l.name,
            Self::Mixed => "mixed",
        }
    }

    fn link_of(self, player: usize) -> Link {
        LINKS[self.link_index(player)]
    }

    fn link_index(self, player: usize) -> usize {
        match self {
            Self::Uniform(l) => LINKS.iter().position(|&k| k == l).expect("known link"),
            Self::Mixed => player % LINKS.len(),
        }
    }
}

/// A different, fixed impairment seed for every player of a run.
fn player_seed(seed: u64, player: usize) -> u64 {
    let mut z = seed ^ (player as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (z ^ (z >> 31)).max(1)
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

struct Settings {
    players: usize,
    profiles: Vec<Profile>,
    seed: u64,
    secs: u64,
    observers: usize,
    repeat: usize,
    hitches: bool,
    json: Option<PathBuf>,
}

fn env_or<T: FromStr>(key: &str, default: T) -> T {
    match std::env::var(key) {
        Ok(v) if !v.trim().is_empty() => v
            .trim()
            .parse()
            .unwrap_or_else(|_| panic!("{key}={v:?} is not a valid value")),
        _ => default,
    }
}

impl Settings {
    fn from_env() -> Self {
        let profiles = std::env::var("AM_NETBENCH_PROFILES")
            .unwrap_or_else(|_| "lan,good,bad,awful,mixed".to_owned())
            .split(',')
            .filter(|p| !p.trim().is_empty())
            .map(|p| {
                Profile::parse(p).unwrap_or_else(|| {
                    panic!("unknown profile {p:?}: use lan, good, bad, awful or mixed")
                })
            })
            .collect::<Vec<_>>();
        let players = env_or("AM_NETBENCH_PLAYERS", 16usize);
        assert!(players >= 2, "AM_NETBENCH_PLAYERS must be at least 2");
        assert!(!profiles.is_empty(), "AM_NETBENCH_PROFILES is empty");
        Self {
            players,
            observers: env_or("AM_NETBENCH_OBSERVERS", 4usize).clamp(1, players),
            profiles,
            seed: env_or("AM_NETBENCH_SEED", 1u64),
            secs: env_or("AM_NETBENCH_SECS", 10u64).max(1),
            repeat: env_or("AM_NETBENCH_REPEAT", 1usize).max(1),
            hitches: env_or("AM_NETBENCH_HITCHES", 0u8) != 0,
            json: std::env::var_os("AM_NETBENCH_JSON").map(PathBuf::from),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Motion and scoring
// ---------------------------------------------------------------------------------------------

/// A player's path: a counter-clockwise circle around the origin at constant speed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Circle {
    radius: f64,
    speed: f64,
    phase: f64,
}

impl Circle {
    /// Player `i`: 10–50 m out, walking to sprinting, spread around the circle.
    fn for_player(i: usize) -> Self {
        const SPEEDS: [f64; 4] = [1.6, 3.0, 5.5, 7.0];
        Self {
            radius: 10.0 + ((i * 7) % 41) as f64,
            speed: SPEEDS[i % SPEEDS.len()],
            phase: i as f64 * 2.399_963,
        }
    }

    fn omega(self) -> f64 {
        self.speed / self.radius
    }

    fn angle(self, t: f64) -> f64 {
        self.phase + self.omega() * t
    }

    fn pos(self, t: f64) -> [f64; 2] {
        let a = self.angle(t);
        [self.radius * a.cos(), self.radius * a.sin()]
    }

    fn vel(self, t: f64) -> [f64; 2] {
        let a = self.angle(t);
        [-self.speed * a.sin(), self.speed * a.cos()]
    }

    /// How long ago (ms) the player was at the angle of `drawn`, seen at time `t` (s).
    fn age_ms(self, t: f64, drawn: [f64; 2]) -> f64 {
        let d = self.angle(t) - drawn[1].atan2(drawn[0]);
        1000.0 * d.sin().atan2(d.cos()) / self.omega()
    }
}

/// One observer frame: when it was drawn (s since start) and where the remote was drawn.
#[derive(Clone, Copy, Debug)]
struct Sample {
    t: f64,
    pos: [f64; 2],
}

#[derive(Default)]
struct Score {
    ages_ms: Vec<f64>,
    errors_cm: Vec<f64>,
    speed_cv_pct: Vec<f64>,
    back_steps: u64,
    jumps: u64,
}

impl Score {
    /// Scores what one observer drew of one remote.
    fn add_track(&mut self, path: Circle, samples: &[Sample]) {
        if samples.len() < 2 {
            return;
        }
        let ages: Vec<f64> = samples.iter().map(|s| path.age_ms(s.t, s.pos)).collect();
        let delay_s = median(&ages) / 1000.0;
        for s in samples {
            let truth = path.pos(s.t - delay_s);
            self.errors_cm
                .push(100.0 * (s.pos[0] - truth[0]).hypot(s.pos[1] - truth[1]));
        }
        let mut speeds = Vec::with_capacity(samples.len());
        for w in samples.windows(2) {
            let (a, b) = (w[0], w[1]);
            let dt = b.t - a.t;
            if dt <= 0.0 {
                continue;
            }
            let d = [b.pos[0] - a.pos[0], b.pos[1] - a.pos[1]];
            let step = d[0].hypot(d[1]);
            let r = a.pos[0].hypot(a.pos[1]).max(1e-3);
            // Counter-clockwise tangent at `a`.
            if d[0] * (-a.pos[1] / r) + d[1] * (a.pos[0] / r) < -0.01 {
                self.back_steps += 1;
            }
            if step > (3.0 * path.speed * dt).max(1.0) {
                self.jumps += 1;
            }
            speeds.push(step / dt);
        }
        if !speeds.is_empty() {
            let n = speeds.len() as f64;
            let mean = speeds.iter().sum::<f64>() / n;
            let var = speeds.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / n;
            self.speed_cv_pct.push(if mean > 1e-3 {
                var.sqrt() / mean * 100.0
            } else {
                0.0
            });
        }
        self.ages_ms.extend(ages);
    }
}

fn median(values: &[f64]) -> f64 {
    percentile(values, 50.0)
}

/// Nearest-rank percentile; NaN when there are no values.
fn percentile(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn max_of(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::NAN, f64::max)
}

// ---------------------------------------------------------------------------------------------
// One run
// ---------------------------------------------------------------------------------------------

struct Report {
    profile: &'static str,
    run: usize,
    players: usize,
    observers: usize,
    seed: u64,
    secs: u64,
    hitches: bool,
    all: Score,
    /// Keyed by the observer's and the remote player's link (indices into `LINKS`).
    by_link: BTreeMap<(usize, usize), Score>,
    late_pct: f64,
    max_late_ms: u32,
    down_kbps: Vec<f64>,
    server_out_kbps: f64,
    rtt_ms: f64,
    loss_pct: f64,
    snapbacks: u64,
    missing_pairs: usize,
}

fn step_all(server: &mut Server, clients: &mut [ClientTransport]) {
    server.step(Instant::now());
    for c in clients.iter_mut() {
        let _ = c.poll();
    }
}

fn connect(profile: Profile, s: &Settings) -> (Server, Vec<ClientTransport>, Vec<PlayerId>) {
    let mut server = Server::bind(ServerConfig {
        name: format!("net bench {}", profile.name()),
        bind: "127.0.0.1:0".to_owned(),
        max_players: u16::try_from(s.players + 8).expect("too many players"),
        rate_limit: RateLimitPolicy {
            handshake_burst: (s.players * 2) as f64,
            handshakes_per_sec: (s.players * 2) as f64,
            ..RateLimitPolicy::default()
        },
        ..ServerConfig::default()
    })
    .expect("bind server");
    let addr = server.local_addr().to_string();
    let mut clients: Vec<ClientTransport> = (0..s.players)
        .map(|i| {
            let mut c = ClientTransport::new();
            c.set_impairment(Some(profile.link_of(i).impairment(player_seed(s.seed, i))));
            c.connect(&addr, format!("Bench{i:03}"), 0x1000 + i as u64)
                .expect("connect player");
            c
        })
        .collect();

    let deadline = Instant::now() + Duration::from_secs(20 + s.players as u64 / 4);
    while Instant::now() < deadline
        && !clients
            .iter()
            .all(|c| c.status() == ConnectionStatus::Connected)
    {
        step_all(&mut server, &mut clients);
        thread::sleep(Duration::from_millis(2));
    }
    let connected = clients
        .iter()
        .filter(|c| c.status() == ConnectionStatus::Connected)
        .count();
    assert_eq!(
        connected,
        s.players,
        "{}: only {connected} of {} players connected",
        profile.name(),
        s.players
    );

    // Advertise the capabilities the shipping client implements, as `netfeel_live` does.
    let hello = americasm_server::encode_lmp3_caps_payload(Lmp3Capabilities::CLIENT_IMPLEMENTED);
    for c in &mut clients {
        let _ = c.send_net_event(americasm_server::EVENT_LMP3_HELLO, &hello);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && !clients.iter().all(|c| {
            c.negotiated_lmp3_caps()
                .contains(Lmp3Capabilities::V3_VEHICLE_TIMESTAMP)
        })
    {
        step_all(&mut server, &mut clients);
        thread::sleep(Duration::from_millis(2));
    }
    let ids = clients
        .iter()
        .map(|c| c.local_player_id().expect("player id"))
        .collect();
    (server, clients, ids)
}

fn run(profile: Profile, s: &Settings, run_no: usize) -> Report {
    let (mut server, mut clients, ids) = connect(profile, s);
    let index_of: HashMap<PlayerId, usize> =
        ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let paths: Vec<Circle> = (0..s.players).map(Circle::for_player).collect();
    // Game-like send cadences: 60 FPS behind the 33 ms send gate, or a 37 FPS client.
    const SEND_MS: [u64; 4] = [33, 54, 35, 40];
    let send_every: Vec<Duration> = (0..s.players)
        .map(|i| Duration::from_millis(SEND_MS[(i / 4) % SEND_MS.len()]))
        .collect();
    let hitch_every: Vec<Duration> = (0..s.players)
        .map(|i| Duration::from_millis(2_300 + (i as u64 * 137) % 900))
        .collect();

    let measured = Duration::from_secs(s.secs);
    let start = Instant::now();
    let mut next_send = vec![start; s.players];
    let mut next_hitch: Vec<Instant> = hitch_every.iter().map(|&h| start + h).collect();
    let mut hitch_until = vec![start; s.players];
    let mut next_frame = start;
    let mut tracks: HashMap<(usize, usize), Vec<Sample>> = HashMap::new();
    let mut counters_from: Option<(Instant, Vec<u64>)> = None;
    let mut snapbacks = 0u64;

    while start.elapsed() < WARMUP + measured {
        let now = Instant::now();
        let t = now.duration_since(start).as_secs_f64();
        for i in 0..s.players {
            if s.hitches && now >= next_hitch[i] {
                next_hitch[i] += hitch_every[i];
                hitch_until[i] = now + HITCH;
            }
            if now < next_send[i] || now < hitch_until[i] {
                continue;
            }
            next_send[i] = now + send_every[i];
            let (p, v) = (paths[i].pos(t), paths[i].vel(t));
            let c = &mut clients[i];
            let _ = c.send_local_state(&PlayerState {
                tick_ms: c.local_tick_ms(),
                pos: [p[0] as f32, p[1] as f32, 20.0],
                vel: [v[0] as f32, v[1] as f32, 0.0],
                heading: (-v[0]).atan2(v[1]) as f32,
                ped_model: 0x1000 + i as u64,
                ..PlayerState::default()
            });
        }

        step_all(&mut server, &mut clients);
        let measuring = now.duration_since(start) >= WARMUP;
        for c in &mut clients {
            let teleports = c.drain_force_teleports().len() as u64;
            if measuring {
                snapbacks += teleports;
            }
        }

        if measuring && counters_from.is_none() {
            for obs in clients.iter_mut().take(s.observers) {
                let _ = obs.take_interp_stats();
            }
            counters_from = Some((
                now,
                ids.iter()
                    .map(|&id| server.client_egress_bytes(id).unwrap_or(0))
                    .collect(),
            ));
        }

        if now >= next_frame {
            next_frame += OBSERVER_FRAME;
            for (o, obs) in clients.iter_mut().enumerate().take(s.observers) {
                // Time the frame at the sampling call itself, as the game does.
                let frame_t = Instant::now().duration_since(start).as_secs_f64();
                let render = obs.render_server_time_ms();
                obs.sample_remote_players_at(render, |id, st, _| {
                    if let Some(&r) = index_of.get(&id)
                        && measuring
                    {
                        tracks.entry((o, r)).or_default().push(Sample {
                            t: frame_t,
                            pos: [f64::from(st.pos[0]), f64::from(st.pos[1])],
                        });
                    }
                });
            }
        }
        thread::sleep(Duration::from_millis(1));
    }

    let (from, eg0) = counters_from.expect("measured window");
    let secs = from.elapsed().as_secs_f64();
    let kbps = |bytes: u64| bytes as f64 * 8.0 / 1000.0 / secs;
    let down_kbps: Vec<f64> = ids
        .iter()
        .zip(&eg0)
        .map(|(&id, &b0)| kbps(server.client_egress_bytes(id).unwrap_or(b0) - b0))
        .collect();
    let server_out_kbps = down_kbps.iter().sum();

    let (mut samples, mut extrapolated, mut max_late_ms) = (0u64, 0u64, 0u32);
    let (mut rtt, mut loss) = (0.0, 0.0);
    for obs in clients.iter_mut().take(s.observers) {
        let st = obs.take_interp_stats();
        samples += st.samples;
        extrapolated += st.extrapolated;
        max_late_ms = max_late_ms.max(st.max_extrapolation_ms);
        rtt += f64::from(obs.rtt_ms());
        loss += f64::from(obs.packet_loss_pct());
    }

    let mut all = Score::default();
    let mut by_link: BTreeMap<(usize, usize), Score> = BTreeMap::new();
    let mut missing_pairs = 0;
    for o in 0..s.observers {
        for r in (0..s.players).filter(|&r| r != o) {
            match tracks.get(&(o, r)) {
                Some(track) if track.len() >= 2 => {
                    all.add_track(paths[r], track);
                    by_link
                        .entry((profile.link_index(o), profile.link_index(r)))
                        .or_default()
                        .add_track(paths[r], track);
                }
                _ => missing_pairs += 1,
            }
        }
    }

    Report {
        profile: profile.name(),
        run: run_no,
        players: s.players,
        observers: s.observers,
        seed: s.seed,
        secs: s.secs,
        hitches: s.hitches,
        all,
        by_link,
        late_pct: if samples == 0 {
            f64::NAN
        } else {
            extrapolated as f64 * 100.0 / samples as f64
        },
        max_late_ms,
        down_kbps,
        server_out_kbps,
        rtt_ms: rtt / s.observers as f64,
        loss_pct: loss / s.observers as f64,
        snapbacks,
        missing_pairs,
    }
}

// ---------------------------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------------------------

fn num(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.2}")
    } else {
        "null".to_owned()
    }
}

impl Report {
    fn row(&self) -> String {
        let a = &self.all;
        format!(
            "| {} | {} | {} | {:.0} / {:.0} / {:.0} | {:.1} / {:.1} / {:.1} | {:.2} | {} | {} / {} | {:.1} | {:.1} / {:.1} | {:.0} | {:.0} | {:.1} | {} | {} |",
            self.profile,
            self.run,
            a.ages_ms.len(),
            percentile(&a.ages_ms, 50.0),
            percentile(&a.ages_ms, 95.0),
            percentile(&a.ages_ms, 99.0),
            percentile(&a.errors_cm, 50.0),
            percentile(&a.errors_cm, 95.0),
            max_of(&a.errors_cm),
            self.late_pct,
            self.max_late_ms,
            a.back_steps,
            a.jumps,
            max_of(&a.speed_cv_pct),
            percentile(&self.down_kbps, 50.0),
            max_of(&self.down_kbps),
            self.server_out_kbps,
            self.rtt_ms,
            self.loss_pct,
            self.snapbacks,
            self.missing_pairs,
        )
    }

    fn json(&self) -> String {
        let a = &self.all;
        let by_link = self
            .by_link
            .iter()
            .map(|(&(obs, rem), sc)| {
                format!(
                    "{{\"observer_link\":\"{}\",\"remote_link\":\"{}\",\"samples\":{},\"latency_p50_ms\":{},\"latency_p95_ms\":{},\"smoothing_p95_cm\":{},\"smoothing_max_cm\":{}}}",
                    LINKS[obs].name,
                    LINKS[rem].name,
                    sc.ages_ms.len(),
                    num(percentile(&sc.ages_ms, 50.0)),
                    num(percentile(&sc.ages_ms, 95.0)),
                    num(percentile(&sc.errors_cm, 95.0)),
                    num(max_of(&sc.errors_cm)),
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"profile\":\"{}\",\"run\":{},\"build\":\"{}\",\"players\":{},\"observers\":{},\"seed\":{},\"secs\":{},\"hitches\":{},\"samples\":{},\"latency_ms\":{{\"p50\":{},\"p95\":{},\"p99\":{}}},\"smoothing_cm\":{{\"p50\":{},\"p95\":{},\"p99\":{},\"max\":{}}},\"speed_cv_pct_worst\":{},\"back_steps\":{},\"jumps\":{},\"late_frames_pct\":{},\"max_late_ms\":{},\"down_kbps_p50\":{},\"down_kbps_max\":{},\"server_out_kbps\":{},\"rtt_ms\":{},\"loss_pct\":{},\"snapbacks\":{},\"missing_pairs\":{},\"by_link\":[{}]}}",
            self.profile,
            self.run,
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            self.players,
            self.observers,
            self.seed,
            self.secs,
            self.hitches,
            a.ages_ms.len(),
            num(percentile(&a.ages_ms, 50.0)),
            num(percentile(&a.ages_ms, 95.0)),
            num(percentile(&a.ages_ms, 99.0)),
            num(percentile(&a.errors_cm, 50.0)),
            num(percentile(&a.errors_cm, 95.0)),
            num(percentile(&a.errors_cm, 99.0)),
            num(max_of(&a.errors_cm)),
            num(max_of(&a.speed_cv_pct)),
            a.back_steps,
            a.jumps,
            num(self.late_pct),
            self.max_late_ms,
            num(percentile(&self.down_kbps, 50.0)),
            num(max_of(&self.down_kbps)),
            num(self.server_out_kbps),
            num(self.rtt_ms),
            num(self.loss_pct),
            self.snapbacks,
            self.missing_pairs,
            by_link,
        )
    }
}

#[test]
#[ignore = "real-time network bench, about 15 s per profile and run: see the header for how to run it"]
fn net_bench() {
    let s = Settings::from_env();
    if cfg!(debug_assertions) {
        println!("note: debug build; use --release for numbers worth comparing");
    }
    println!(
        "\nnet bench: {} players, {} observers, seed {}, {} s measured after {} s warm-up, hitches {}",
        s.players,
        s.observers,
        s.seed,
        s.secs,
        WARMUP.as_secs(),
        if s.hitches { "on" } else { "off" },
    );
    println!(
        "| Profile | Run | Samples | Latency p50 / p95 / p99 ms | Smoothing p50 / p95 / max cm | Late frames % | Max late ms | Back steps / jumps | Worst speed CV % | Down kbit/s p50 / max | Server out kbit/s | RTT ms | Loss % | Snapbacks | Missing pairs |"
    );
    println!("|---|---:|---:|---|---|---:|---:|---|---:|---|---:|---:|---:|---:|---:|");
    let mut json_lines = Vec::new();
    let mut reports = Vec::new();
    for &profile in &s.profiles {
        for run_no in 1..=s.repeat {
            let r = run(profile, &s, run_no);
            println!("{}", r.row());
            json_lines.push(r.json());
            reports.push(r);
        }
    }

    let split: Vec<&Report> = reports.iter().filter(|r| r.by_link.len() > 1).collect();
    if !split.is_empty() {
        println!("\nBy the observer's and the remote player's link:");
        println!(
            "| Profile | Run | Observer link | Remote link | Samples | Latency p50 / p95 ms | Smoothing p95 / max cm |"
        );
        println!("|---|---:|---|---|---:|---|---|");
        for r in split {
            for (&(obs, rem), sc) in &r.by_link {
                println!(
                    "| {} | {} | {} | {} | {} | {:.0} / {:.0} | {:.1} / {:.1} |",
                    r.profile,
                    r.run,
                    LINKS[obs].name,
                    LINKS[rem].name,
                    sc.ages_ms.len(),
                    percentile(&sc.ages_ms, 50.0),
                    percentile(&sc.ages_ms, 95.0),
                    percentile(&sc.errors_cm, 95.0),
                    max_of(&sc.errors_cm),
                );
            }
        }
    }

    if s.repeat > 1 {
        println!("\nMedian over {} runs:", s.repeat);
        println!(
            "| Profile | Latency p95 ms | Smoothing p95 cm | Late frames % | Down kbit/s p50 |"
        );
        println!("|---|---:|---:|---:|---:|");
        for &profile in &s.profiles {
            let runs: Vec<&Report> = reports
                .iter()
                .filter(|r| r.profile == profile.name())
                .collect();
            let med =
                |f: &dyn Fn(&Report) -> f64| median(&runs.iter().map(|r| f(r)).collect::<Vec<_>>());
            println!(
                "| {} | {:.0} | {:.1} | {:.2} | {:.0} |",
                profile.name(),
                med(&|r| percentile(&r.all.ages_ms, 95.0)),
                med(&|r| percentile(&r.all.errors_cm, 95.0)),
                med(&|r| r.late_pct),
                med(&|r| percentile(&r.down_kbps, 50.0)),
            );
        }
    }

    for r in &reports {
        if r.missing_pairs > 0 {
            println!(
                "warning: {} run {}: {} observer/player pairs never saw each other",
                r.profile, r.run, r.missing_pairs
            );
        }
    }
    if let Some(path) = &s.json {
        let mut text = json_lines.join("\n");
        text.push('\n');
        std::fs::write(path, text).expect("write AM_NETBENCH_JSON");
        println!("\nwrote {}", path.display());
    }
    assert!(
        reports.iter().all(|r| !r.all.ages_ms.is_empty()),
        "a run measured no remote players"
    );
}

// ---------------------------------------------------------------------------------------------
// Checks of the scoring itself (fast, no network)
// ---------------------------------------------------------------------------------------------

/// 60 FPS frames over 4 s of a player drawn `delay_s` behind the truth.
fn delayed_frames(path: Circle, delay_s: f64) -> Vec<Sample> {
    (0..240)
        .map(|f| {
            let t = 1.0 + f as f64 / 60.0;
            Sample {
                t,
                pos: path.pos(t - delay_s),
            }
        })
        .collect()
}

#[test]
fn a_steady_delay_is_latency_not_smoothing_error() {
    for i in 0..8 {
        let path = Circle::for_player(i);
        let mut sc = Score::default();
        sc.add_track(path, &delayed_frames(path, 0.120));
        assert!(
            (percentile(&sc.ages_ms, 5.0) - 120.0).abs() < 0.01
                && (percentile(&sc.ages_ms, 95.0) - 120.0).abs() < 0.01,
            "player {i}: latency"
        );
        assert!(max_of(&sc.errors_cm) < 0.01, "player {i}: smoothing");
        assert_eq!((sc.back_steps, sc.jumps), (0, 0), "player {i}");
        assert!(sc.speed_cv_pct[0] < 0.01, "player {i}: speed");
    }
}

#[test]
fn a_freeze_then_snap_shows_up_as_smoothing_error_and_a_jump() {
    let path = Circle::for_player(3); // 7 m/s on a 31 m circle
    let mut frames = delayed_frames(path, 0.100);
    let frozen = frames[100].pos;
    for f in &mut frames[101..130] {
        f.pos = frozen; // about half a second without updates, then a snap back
    }
    let mut sc = Score::default();
    sc.add_track(path, &frames);
    assert!(max_of(&sc.errors_cm) > 300.0, "{}", max_of(&sc.errors_cm));
    assert!(percentile(&sc.errors_cm, 50.0) < 0.01);
    assert_eq!(sc.jumps, 1);
    assert!(sc.speed_cv_pct[0] > 50.0);
}

#[test]
fn a_step_backwards_is_counted() {
    let path = Circle::for_player(1);
    let mut frames = delayed_frames(path, 0.080);
    frames[50].pos = frames[48].pos;
    let mut sc = Score::default();
    sc.add_track(path, &frames);
    assert_eq!(sc.back_steps, 1);
}

#[test]
fn profiles_seeds_and_paths_are_fixed() {
    assert_eq!(Profile::parse(" Bad "), Some(Profile::Uniform(LINKS[2])));
    assert_eq!(Profile::parse("mixed"), Some(Profile::Mixed));
    assert_eq!(Profile::parse("dialup"), None);
    assert_eq!(Profile::Mixed.link_of(5).name, "good");
    assert_eq!(Profile::Uniform(LINKS[3]).link_index(0), 3);
    assert_eq!(player_seed(1, 0), player_seed(1, 0));
    assert_ne!(player_seed(1, 0), player_seed(1, 1));
    assert_ne!(player_seed(1, 0), player_seed(2, 0));
    // Everyone stays within 100 m of everyone else, inside the server's view range.
    assert!((0..256).all(|i| (10.0..=50.0).contains(&Circle::for_player(i).radius)));
    assert!((percentile(&[3.0, 1.0, 2.0, 4.0], 50.0) - 2.0).abs() < f64::EPSILON);
    assert!(percentile(&[], 50.0).is_nan());
}
