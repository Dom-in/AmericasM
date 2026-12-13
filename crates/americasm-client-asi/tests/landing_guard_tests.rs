//! The landing guard after teleports and at the boot spawn.

use std::time::{Duration, Instant};

use americasm::world_sync::{
    LANDING_GUARD_MAX, LANDING_SETTLE, LandingAction, LandingGuard, SPAWN_LANDING_HOLD,
};

const SPOT: [f32; 3] = [-5352.7, 3491.5, 66.8];

#[test]
fn a_teleport_guard_is_done_after_standing() {
    let t0 = Instant::now();
    let mut g = LandingGuard::new(SPOT, 0.0, t0);
    assert_eq!(g.step(66.8, Some(65.8), t0), LandingAction::Wait);
    assert_eq!(
        g.step(66.8, Some(65.8), t0 + LANDING_SETTLE),
        LandingAction::Done
    );
}

#[test]
fn a_teleport_guard_puts_a_fall_back_and_gives_up_in_time() {
    let t0 = Instant::now();
    let mut g = LandingGuard::new(SPOT, 0.0, t0);
    assert_eq!(g.step(-105.0, None, t0), LandingAction::PutBack);
    assert_eq!(
        g.step(-105.0, None, t0 + LANDING_GUARD_MAX),
        LandingAction::GiveUp
    );
}

#[test]
fn the_spawn_guard_keeps_watching_after_the_player_stood() {
    let t0 = Instant::now();
    let mut g = LandingGuard::holding(SPOT, 1.0, t0, SPAWN_LANDING_HOLD);
    // Stands well past the usual settle time.
    assert_eq!(g.step(66.8, Some(65.8), t0), LandingAction::Wait);
    let later = t0 + LANDING_SETTLE + Duration::from_secs(10);
    assert_eq!(g.step(66.8, Some(65.8), later), LandingAction::Wait);
    // The ground gives way 15 s in: put back.
    let fall = t0 + Duration::from_secs(15);
    assert_eq!(g.step(20.0, None, fall), LandingAction::PutBack);
    assert_eq!(g.put_backs, 1);
    // Back on the spot and standing at the end of the hold: done.
    assert_eq!(
        g.step(66.8, Some(65.8), fall + Duration::from_secs(1)),
        LandingAction::Wait
    );
    assert_eq!(
        g.step(66.8, Some(65.8), t0 + SPAWN_LANDING_HOLD),
        LandingAction::Done
    );
}

#[test]
fn the_spawn_guard_gives_up_when_still_falling_at_the_end() {
    let t0 = Instant::now();
    let mut g = LandingGuard::holding(SPOT, 0.0, t0, SPAWN_LANDING_HOLD);
    assert_eq!(
        g.step(
            -50.0,
            None,
            t0 + SPAWN_LANDING_HOLD - Duration::from_millis(1)
        ),
        LandingAction::PutBack
    );
    assert_eq!(
        g.step(-50.0, None, t0 + SPAWN_LANDING_HOLD),
        LandingAction::GiveUp
    );
}
