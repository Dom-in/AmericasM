//! Acknowledged, stationary Near peers are quiet between 15-tick heartbeats.
//! Isolate this one suppression window on an otherwise identical packet tape.
use super::{
    CLEAN, PacketPayload, Pause, PlayerState, RUNNER, Readout, UnreliableMsg, decode_packet,
    publish_route, resample_player_state, route, view,
};

const TURN: u64 = 6750;

fn turning(ms: u64) -> PlayerState {
    let mut state = route(ms);
    // Stand after the second brake, then pivot in place 90 degrees in 200 ms.
    state.heading -= std::f32::consts::FRAC_PI_2 * ms.saturating_sub(TURN).min(200) as f32 / 200.;
    state
}

fn summary(values: &mut [f32]) -> [f32; 4] {
    values.sort_by(f32::total_cmp);
    [50, 95, 99, 100].map(|p| values[(values.len() * p).div_ceil(100) - 1])
}

#[test]
fn compare_confirmed_idle_turn_with_continuous_publications() {
    for (link, seeds) in [(CLEAN, 1), (RUNNER, 128)] {
        for (fps, recipient) in [(30, 6), (60, 7)] {
            let mut reference = Vec::new();
            for suppress in [false, true] {
                let mut worst = 0_f32;
                let mut worst_case = String::new();
                let mut stats = Readout::default();
                let mut early = Vec::new();
                let mut errors = Vec::new();
                let mut delay = Vec::new();
                for seed in 1..=seeds {
                    for phase in [0, 10, 20, 30] {
                        let mut tape = publish_route(
                            link,
                            link,
                            Pause::None,
                            seed * 0x1234_5678,
                            phase,
                            resample_player_state,
                            turning,
                        );
                        let mut first_turn = None;
                        let mut received_rest = false;
                        // Condition on an already acknowledged rest by 6400ms. Keep the
                        // same random arrival/loss per publication for both observers.
                        tape.arrivals.retain(|(arrival, bytes)| {
                            let PacketPayload::Unreliable(UnreliableMsg::StateSnapshot {
                                server_tick,
                                server_time_ms,
                                states,
                            }) = decode_packet(bytes).unwrap().payload
                            else {
                                unreachable!()
                            };
                            let state = &states[0];
                            let idle = state.vel == [0.; 3]
                                && (state.heading.to_degrees() - 90.).abs() < 0.01;
                            if server_time_ms > 6100 && idle && *arrival < 6350. {
                                received_rest = true;
                            }
                            if suppress && server_time_ms >= 6400 && idle {
                                return (server_tick - recipient - 2).is_multiple_of(15);
                            }
                            if suppress && seed == 72 && phase == 10 && fps == 30
                                && (6750..=7050).contains(&server_time_ms) {
                                println!("pivot seed={seed} stamp={server_time_ms} arrival={arrival:.2} deg={:.3}",state.heading.to_degrees());
                            }
                            if server_time_ms >= 6400 && !idle {
                                first_turn.get_or_insert((server_time_ms, *arrival));
                            }
                            true
                        });
                        assert!(received_rest);
                        let (stamp, arrival) = first_turn.unwrap();
                        if suppress {
                            assert_eq!((stamp, arrival), reference[early.len()]);
                        } else {
                            reference.push((stamp, arrival));
                        }
                        let frames = view(&tape, fps, fps, false);
                        stats.record(&frames);
                        let first = frames.iter().find(|f| f.wall as f64 >= arrival).unwrap();
                        assert!(first.wall as f64 - arrival < (1000_u64.div_ceil(fps)) as f64);
                        let mut peak = 0_f32;
                        let mut turn_error = 0_f32;
                        for f in &frames {
                            if (6500..7100).contains(&f.source) {
                                let err =
                                    (f.heading - turning(f.source).heading).abs().to_degrees();
                                turn_error = turn_error.max(err);
                                if err > worst {
                                    worst = err;
                                    worst_case = format!(
                                        "seed={seed} phase={phase} stamp={stamp} arrival={arrival:.2} poll={} source={} peak_source={} peak_wall={} facing={:.3} expected={:.3}",
                                        first.wall,
                                        first.source,
                                        f.source,
                                        f.wall,
                                        f.heading.to_degrees(),
                                        turning(f.source).heading.to_degrees()
                                    );
                                }
                                if f.wall < first.wall && f.source < TURN {
                                    assert!(err < 0.01, "turn before receiving the update");
                                }
                                if f.source < TURN {
                                    peak = peak.max(err);
                                    // The exact onset is unknowable inside one publication interval.
                                    if !suppress && link.loss == 0. && f.source + 40 <= TURN {
                                        assert!(
                                            err < 0.01,
                                            "early turn outside last interval {err} deg"
                                        );
                                    }
                                }
                                delay.push((f.wall - f.source) as f32);
                            }
                        }
                        if seed == 1 && phase == 0 {
                            println!(
                                "{} fps={fps} suppressed={suppress} turn stamp={stamp} arrival={arrival:.2} poll={} source={} facing={:.3} deg",
                                link.name,
                                first.wall,
                                first.source,
                                first.heading.to_degrees()
                            );
                        }
                        if seed == 72 && phase == 10 {
                            println!(
                                "pivot fps={fps} suppressed={suppress} seed={seed} phase={phase} peak_deg={turn_error:.3}"
                            );
                        }
                        early.push(peak);
                        errors.push(turn_error);
                    }
                }
                println!(
                    "{} fps={fps} suppressed={suppress} n={} p50/95/99/max early_deg={:.3?} turn_deg={:.3?} delay_ms={:.3?} rollback_cm={:.3?} walk_cm={:.3?} sprint_cm={:.3?}",
                    link.name,
                    early.len(),
                    summary(&mut early),
                    summary(&mut errors),
                    summary(&mut delay),
                    summary(&mut stats.brake_cm),
                    summary(&mut stats.walk_cm),
                    summary(&mut stats.travel_cm)
                );
                println!("worst {worst_case}");
            }
        }
    }
}
