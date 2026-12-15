//! Keeps the player where their own feet, the server and server scripts put them while the
//! game's main story script runs (see `story_guard`).
//!
//! The guard drops the story script's direct moves, but the script has other ways to place its
//! character: a scripted scene that holds an actor on its marks, a respawn of its own. Seen
//! live, the player was held 20 m off their spot after entering the world and carried 800 m to
//! the story's start 47 s later, and the server pulled them back each time.
//!
//! So every move the client makes itself is noted here ([`note_own_move`]), and
//! [`MoveKeeper`] looks at the player's position once a tick: a jump no player makes on foot,
//! to a place the client did not send them, is undone before the server hears of it.

use std::cell::RefCell;
use std::time::{Duration, Instant};

/// A step across the ground longer than this in one tick is looked at.
pub const JUMP_M: f32 = 8.0;
/// Getting into or out of a car explains a step up to this long.
pub const SEAT_JUMP_M: f32 = 60.0;
/// Faster than this is no fall, blast or car hit: the player was placed.
pub const JUMP_SPEED_MPS: f32 = 150.0;
/// How long a move of the client's own explains a jump.
pub const OWN_MOVE_FOR: Duration = Duration::from_secs(2);
/// How close to the place the client sent the player a jump must end to be that move.
pub const OWN_MOVE_NEAR_M: f32 = 15.0;

/// One move the client made itself: where to (`None` when the call does not say), and when.
#[derive(Clone, Copy, Debug)]
struct OwnMove {
    to: Option<[f32; 3]>,
    at: Instant,
}

const OWN_MOVES: usize = 8;

thread_local! {
    /// The client's last moves of the player, newest first. Script thread only.
    static OWN: RefCell<[Option<OwnMove>; OWN_MOVES]> = const { RefCell::new([None; OWN_MOVES]) };
}

/// Notes a move the client makes itself (a teleport of its own, a server script's call):
/// `to` is where it puts the player, when the call says.
pub fn note_own_move(to: Option<[f32; 3]>) {
    note_own_move_at(to, Instant::now());
}

fn note_own_move_at(to: Option<[f32; 3]>, at: Instant) {
    OWN.with(|own| {
        if let Ok(mut own) = own.try_borrow_mut() {
            own.rotate_right(1);
            own[0] = Some(OwnMove { to, at });
        }
    });
}

/// True when a jump that ends at `pos` is a move the client made itself a moment ago.
pub fn own_move_to(pos: [f32; 3], now: Instant) -> bool {
    OWN.with(|own| {
        let Ok(own) = own.try_borrow() else {
            return true;
        };
        own.iter().flatten().any(|m| {
            now.saturating_duration_since(m.at) <= OWN_MOVE_FOR
                && m.to
                    .is_none_or(|to| ground_dist(to, pos) <= OWN_MOVE_NEAR_M)
        })
    })
}

fn ground_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]);
    (dx * dx + dy * dy).sqrt()
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// What [`MoveKeeper::step`] makes of one tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Nothing to see: the player moved as players do.
    Fine,
    /// A jump the client made itself.
    Ours { from: [f32; 3], dist: f32 },
    /// A jump nobody on the client's side asked for: put the player back at `back_to`.
    Foreign {
        back_to: [f32; 3],
        dist: f32,
        speed: f32,
    },
}

/// Watches the local player's position from tick to tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct MoveKeeper {
    last: Option<Last>,
    undone: u32,
}

#[derive(Clone, Copy, Debug)]
struct Last {
    pos: [f32; 3],
    at: Instant,
    in_vehicle: bool,
}

impl MoveKeeper {
    /// Moves undone so far.
    pub fn undone(&self) -> u32 {
        self.undone
    }

    /// Forgets the last position: the next tick starts fresh (a new session, a new world).
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// One tick: the player's position, whether they sit in a vehicle, and whether a jump to
    /// that position is the client's own doing ([`own_move_to`]).
    pub fn step(&mut self, pos: [f32; 3], in_vehicle: bool, ours: bool, now: Instant) -> Step {
        if !pos.iter().all(|c| c.is_finite()) {
            return Step::Fine;
        }
        let here = Last {
            pos,
            at: now,
            in_vehicle,
        };
        let Some(last) = self.last.replace(here) else {
            return Step::Fine;
        };
        // A car carries its driver as fast as it likes.
        if in_vehicle && last.in_vehicle {
            return Step::Fine;
        }
        let ground = ground_dist(last.pos, pos);
        // Getting in or out moves the player to the seat or the door, a warp into a car from
        // across the street further.
        let seat_change = in_vehicle != last.in_vehicle;
        if ground <= if seat_change { SEAT_JUMP_M } else { JUMP_M } {
            return Step::Fine;
        }
        let far = dist(last.pos, pos);
        let dt = now
            .saturating_duration_since(last.at)
            .as_secs_f32()
            .max(0.001);
        let speed = far / dt;
        if speed <= JUMP_SPEED_MPS {
            return Step::Fine;
        }
        if ours {
            return Step::Ours {
                from: last.pos,
                dist: far,
            };
        }
        // The spot the player stood on stays the one to go back to.
        self.last = Some(Last {
            pos: last.pos,
            at: now,
            in_vehicle: false,
        });
        self.undone = self.undone.saturating_add(1);
        Step::Foreign {
            back_to: last.pos,
            dist: far,
            speed,
        }
    }
}

/// Test setting `AMERICASM_STORY_MOVES`: `log` only logs a foreign move, anything else (and
/// unset) undoes it.
pub fn undo_on(env: Option<&str>) -> bool {
    !env.is_some_and(|v| v.trim().eq_ignore_ascii_case("log"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT: [f32; 3] = [-5352.0, 3490.8, 66.8];

    fn ms(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn walking_running_and_falling_are_left_alone() {
        let t0 = Instant::now();
        let mut k = MoveKeeper::default();
        assert_eq!(k.step(SPOT, false, false, t0), Step::Fine);
        // A sprint, tick by tick.
        let mut pos = SPOT;
        for n in 1..=40 {
            pos[0] += 0.4;
            assert_eq!(k.step(pos, false, false, ms(t0, n * 50)), Step::Fine);
        }
        // A fall at full speed: straight down, however far in one tick.
        pos[2] -= 30.0;
        assert_eq!(k.step(pos, false, false, ms(t0, 2050)), Step::Fine);
        // A long hitch while running: far, but no faster than a player moves.
        pos[0] += 9.0;
        assert_eq!(k.step(pos, false, false, ms(t0, 3350)), Step::Fine);
        assert_eq!(k.undone(), 0);
    }

    #[test]
    fn a_jump_nobody_asked_for_goes_back_to_where_the_player_stood() {
        let t0 = Instant::now();
        let mut k = MoveKeeper::default();
        k.step(SPOT, false, false, t0);
        // Held 20 m off, tick after tick, as the story's scene did.
        let held = [SPOT[0] + 20.0, SPOT[1], SPOT[2]];
        for n in 1..=5 {
            match k.step(held, false, false, ms(t0, n * 100)) {
                Step::Foreign { back_to, dist, .. } => {
                    assert_eq!(back_to, SPOT);
                    assert!((dist - 20.0).abs() < 0.01);
                }
                other => panic!("tick {n}: {other:?}"),
            }
        }
        assert_eq!(k.undone(), 5);
        // Back on the spot after the undo: nothing more to do, and walking on is fine.
        assert_eq!(k.step(SPOT, false, false, ms(t0, 600)), Step::Fine);
        // Carried 800 m to the story's start.
        let far = [-4918.6, 2839.3, 33.7];
        assert!(matches!(
            k.step(far, false, false, ms(t0, 700)),
            Step::Foreign { back_to, .. } if back_to == SPOT
        ));
    }

    #[test]
    fn the_clients_own_moves_and_cars_are_not_undone() {
        let t0 = Instant::now();
        let mut k = MoveKeeper::default();
        k.step(SPOT, false, false, t0);
        let there = [SPOT[0] + 500.0, SPOT[1], SPOT[2]];
        assert!(matches!(
            k.step(there, false, true, ms(t0, 100)),
            Step::Ours { from, .. } if from == SPOT
        ));
        // The new place is where the player now stands.
        assert_eq!(k.step(there, false, false, ms(t0, 200)), Step::Fine);
        // Warped into a car across the street, driven off fast, and out again.
        let seat = [there[0] + 12.0, there[1], there[2]];
        assert_eq!(k.step(seat, true, false, ms(t0, 300)), Step::Fine);
        let road = [seat[0] + 40.0, seat[1], seat[2]];
        assert_eq!(k.step(road, true, false, ms(t0, 400)), Step::Fine);
        let door = [road[0] + 9.0, road[1], road[2]];
        assert_eq!(k.step(door, false, false, ms(t0, 450)), Step::Fine);
        assert_eq!(k.undone(), 0);
        // Taken out of a car and carried 800 m in the same tick, as the story's start did: back
        // to where the car was.
        assert_eq!(k.step(road, true, false, ms(t0, 500)), Step::Fine);
        let far = [road[0] + 800.0, road[1], road[2]];
        assert!(matches!(
            k.step(far, false, false, ms(t0, 600)),
            Step::Foreign { back_to, .. } if back_to == road
        ));
        assert_eq!(k.step(road, false, false, ms(t0, 700)), Step::Fine);
        // A reset forgets the spot: the first tick of a new session is never a jump.
        k.reset();
        assert_eq!(k.step(SPOT, false, false, ms(t0, 500)), Step::Fine);
    }

    #[test]
    fn an_own_move_explains_a_jump_to_its_place_for_a_moment() {
        let t0 = Instant::now();
        note_own_move_at(Some(SPOT), t0);
        assert!(own_move_to(
            [SPOT[0] + 3.0, SPOT[1], SPOT[2] - 40.0],
            ms(t0, 500)
        ));
        // Somewhere else is not that move, and after a while neither is the spot.
        assert!(!own_move_to(
            [SPOT[0] + 45.0, SPOT[1], SPOT[2]],
            ms(t0, 500)
        ));
        assert!(!own_move_to(SPOT, ms(t0, 2500)));
        // A call that does not say where to explains any jump, for as long.
        note_own_move_at(None, ms(t0, 3000));
        assert!(own_move_to([0.0, 0.0, 0.0], ms(t0, 3100)));
        assert!(!own_move_to([0.0, 0.0, 0.0], ms(t0, 5100)));
    }

    #[test]
    fn the_test_setting_only_logs() {
        assert!(undo_on(None));
        assert!(undo_on(Some("")));
        assert!(undo_on(Some("on")));
        assert!(!undo_on(Some("log")));
        assert!(!undo_on(Some(" LOG ")));
    }
}
