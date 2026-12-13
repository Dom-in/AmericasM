//! When other players' jumps start, and how they are played.

use std::time::{Duration, Instant};

use americasm::remote_actions::{
    JUMP_AHEAD_M, JUMP_MIN_GAP, PED_ORIGIN_ABOVE_FEET_M, REQUEST_LEN, RemoteAction, RemoteActions,
    RemoteMotion, jump_request,
};
use americasm_proto::player_flags;

fn moving(vel: [f32; 3]) -> RemoteMotion {
    RemoteMotion {
        flags: 0,
        vel,
        busy: false,
    }
}

fn flagged(jumping: bool) -> RemoteMotion {
    RemoteMotion {
        // FALLING with the jump flag off: the sender sends flags.
        flags: if jumping {
            player_flags::JUMPING
        } else {
            player_flags::FALLING
        },
        vel: [0.0; 3],
        busy: false,
    }
}

#[test]
fn a_take_off_starts_one_jump() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    assert_eq!(a.step(moving([0.0, 0.0, 0.0]), t0), None);
    let start = a.step(moving([1.0, 0.0, 4.0]), t0 + Duration::from_millis(40));
    assert_eq!(start, Some(RemoteAction::Jump));
    // Still rising, then falling and landing: the same jump.
    for (i, vz) in [3.0, 1.0, -2.0, -4.0, 0.0].into_iter().enumerate() {
        let t = t0 + Duration::from_millis(80 + 40 * i as u64);
        assert_eq!(a.step(moving([1.0, 0.0, vz]), t), None);
    }
    assert_eq!(a.jumps(), 1);
}

#[test]
fn stairs_and_slopes_are_not_jumps() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    for i in 0..50 {
        let t = t0 + Duration::from_millis(40 * i);
        assert_eq!(a.step(moving([3.0, 0.0, 1.8]), t), None);
    }
    assert_eq!(a.jumps(), 0);
}

#[test]
fn two_hops_in_a_row_both_play() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    assert!(a.step(moving([0.0, 0.0, 4.0]), t0).is_some());
    assert_eq!(
        a.step(moving([0.0, 0.0, 0.0]), t0 + Duration::from_millis(800)),
        None
    );
    assert!(
        a.step(moving([0.0, 0.0, 4.0]), t0 + Duration::from_millis(1000))
            .is_some()
    );
    assert_eq!(a.jumps(), 2);
}

#[test]
fn a_flicker_inside_one_jump_is_not_a_second_jump() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    assert!(a.step(moving([0.0, 0.0, 4.0]), t0).is_some());
    assert_eq!(
        a.step(moving([0.0, 0.0, 2.0]), t0 + Duration::from_millis(40)),
        None
    );
    let soon = t0 + JUMP_MIN_GAP - Duration::from_millis(10);
    assert_eq!(a.step(moving([0.0, 0.0, 3.0]), soon), None);
    assert_eq!(a.jumps(), 1);
}

#[test]
fn the_flag_wins_over_the_speed() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    // A fast rise with the jump flag off (a respawn, a lift) is not a jump.
    let mut m = flagged(false);
    m.vel = [0.0, 0.0, 6.0];
    assert_eq!(a.step(m, t0), None);
    // The flag's rising edge is, even before the height moves.
    let t1 = t0 + Duration::from_millis(40);
    assert_eq!(a.step(flagged(true), t1), Some(RemoteAction::Jump));
    assert_eq!(a.step(flagged(true), t1 + Duration::from_millis(40)), None);
}

#[test]
fn no_jump_in_a_car_or_after_a_snap() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    let mut m = moving([0.0, 0.0, 5.0]);
    m.busy = true;
    assert_eq!(a.step(m, t0), None);
    // Still the same rise when it is free again: no late jump.
    m.busy = false;
    assert_eq!(a.step(m, t0 + Duration::from_millis(40)), None);
    assert_eq!(a.jumps(), 0);
}

#[test]
fn bad_numbers_are_not_jumps() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    assert_eq!(a.step(moving([0.0, 0.0, f32::NAN]), t0), None);
    assert_eq!(
        a.step(
            moving([0.0, 0.0, f32::INFINITY]),
            t0 + Duration::from_millis(40)
        ),
        None
    );
    let start = a.step(moving([f32::NAN, 2.0, 4.0]), t0 + Duration::from_millis(80));
    assert_eq!(start, Some(RemoteAction::Jump));
}

fn f32_at(r: &[u8; REQUEST_LEN], off: usize) -> f32 {
    f32::from_le_bytes(r[off..off + 4].try_into().unwrap())
}

fn u32_at(r: &[u8; REQUEST_LEN], off: usize) -> u32 {
    u32::from_le_bytes(r[off..off + 4].try_into().unwrap())
}

#[test]
fn the_jump_request_matches_the_games() {
    let r = jump_request([100.0, 200.0, 31.0], 0.0);
    assert_eq!(u32_at(&r, 0x00), 0x1_0000);
    assert_eq!(u32_at(&r, 0x04), 0x1_ffff);
    // From the ped's feet ...
    let ground = 31.0 - PED_ORIGIN_ABOVE_FEET_M;
    assert_eq!(
        [f32_at(&r, 0x50), f32_at(&r, 0x54), f32_at(&r, 0x58)],
        [100.0, 200.0, ground]
    );
    // ... to the point ahead (heading 0 faces +y).
    assert_eq!(
        [f32_at(&r, 0x60), f32_at(&r, 0x64), f32_at(&r, 0x68)],
        [100.0, 200.0 + JUMP_AHEAD_M, ground]
    );
    assert_eq!(f32_at(&r, 0x6c), JUMP_AHEAD_M);
    assert_eq!(u32_at(&r, 0xa0), 0x200);
    assert_eq!([f32_at(&r, 0xb0), f32_at(&r, 0xb4)], [0.0, 1.0e8]);
    assert_eq!(f32_at(&r, 0xc0), -1.0);
    // Everything else is zero.
    for off in (0..REQUEST_LEN).step_by(4) {
        if ![
            0x00, 0x04, 0x50, 0x54, 0x58, 0x60, 0x64, 0x68, 0x6c, 0xa0, 0xb4, 0xc0,
        ]
        .contains(&off)
        {
            assert_eq!(u32_at(&r, off), 0, "offset {off:#x}");
        }
    }
}

#[test]
fn the_jump_aims_where_the_ped_faces() {
    // A quarter turn counter-clockwise faces -x.
    let r = jump_request([0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2);
    assert!((f32_at(&r, 0x60) + JUMP_AHEAD_M).abs() < 1e-5);
    assert!(f32_at(&r, 0x64).abs() < 1e-5);
}

#[test]
fn once_flags_came_the_speed_rule_is_off() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    assert!(a.step(flagged(true), t0).is_some());
    assert_eq!(
        a.step(flagged(false), t0 + Duration::from_millis(900)),
        None
    );
    // A rise with no flags at all now (a lift) is still not a jump.
    let later = t0 + Duration::from_secs(3);
    assert_eq!(a.step(moving([0.0, 0.0, 5.0]), later), None);
    assert_eq!(a.jumps(), 1);
}

#[test]
fn vaults_and_climbs_do_not_play_a_jump() {
    let t0 = Instant::now();
    let mut a = RemoteActions::default();
    let mut m = flagged(false);
    m.flags = player_flags::VAULTING | player_flags::CLIMBING;
    m.vel = [0.0, 0.0, 4.0];
    assert_eq!(a.step(m, t0), None);
}
