//! Test-only exchange between the live server exercise and the ASI sampler.
//! One row per observer frame including warmup, repeats and every unseen pose.
//! This is an offline measurement file, separate from the network protocol.

use americasm_proto::client::{VehicleMotion, VehicleStamp};
use std::io::Write;

#[derive(Debug, PartialEq)]
pub struct Frame {
    pub us: u64,
    pub dt: f32,
    pub measured: bool,
    pub render_ms: u64,
    pub interval_ms: u64,
    /// Exclusive end in Trace::poses. The final pose is the current state.
    pub end: usize,
}

#[derive(Debug, PartialEq)]
pub struct Trace {
    pub speed: f32,
    pub radius: f32,
    pub phase: f32,
    pub frames: Vec<Frame>,
    pub poses: Vec<VehicleMotion>,
}

impl Trace {
    pub fn write(&self, mut out: impl Write) -> std::io::Result<()> {
        writeln!(
            out,
            "car-v1 {} {} {} {} {}",
            self.speed,
            self.radius,
            self.phase,
            self.frames.len(),
            self.poses.len()
        )?;
        let mut start = 0;
        for f in &self.frames {
            assert!(start < f.end);
            write!(
                out,
                "{} {} {} {} {} {}",
                f.us, f.dt, f.measured, f.render_ms, f.interval_ms, f.end
            )?;
            for p in &self.poses[start..f.end] {
                write!(out, " {} {}", p.stamp.tick, p.stamp.server_ms)?;
                for x in p
                    .pos
                    .iter()
                    .chain(&p.rot_quat)
                    .chain(&p.vel)
                    .chain(&p.ang_vel)
                    .chain([&p.steer_angle])
                {
                    write!(out, " {x}")?;
                }
            }
            writeln!(out)?;
            start = f.end;
        }
        assert_eq!(start, self.poses.len());
        out.flush()
    }

    pub fn read(input: &str) -> Self {
        let mut rows = input.lines();
        let mut fields = rows
            .next()
            .expect("missing header")
            .split_ascii_whitespace();
        macro_rules! field {
            ($row:ident) => {
                $row.next().expect("short row").parse().expect("bad field")
            };
        }
        assert_eq!(fields.next(), Some("car-v1"));
        let speed: f32 = field!(fields);
        let radius: f32 = field!(fields);
        let phase: f32 = field!(fields);
        let count: usize = field!(fields);
        let points: usize = field!(fields);
        assert!(
            fields.next().is_none()
                && speed.is_finite()
                && speed > 0.
                && phase.is_finite()
                && radius.is_finite()
                && radius > 0.
        );
        let mut poses = Vec::new();
        let mut frames: Vec<Frame> = Vec::new();
        for row in rows {
            let mut r = row.split_ascii_whitespace();
            let f = Frame {
                us: field!(r),
                dt: field!(r),
                measured: field!(r),
                render_ms: field!(r),
                interval_ms: field!(r),
                end: field!(r),
            };
            assert!(f.dt > 0. && f.dt.is_finite() && f.interval_ms > 0 && f.end > poses.len());
            if let Some(last) = frames.last() {
                assert!(f.us > last.us && (!last.measured || f.measured));
            }
            while poses.len() < f.end {
                let stamp = VehicleStamp {
                    tick: field!(r),
                    server_ms: field!(r),
                };
                let mut scalar = || {
                    let value: f32 = field!(r);
                    assert!(value.is_finite());
                    value
                };
                poses.push(VehicleMotion {
                    stamp,
                    pos: std::array::from_fn(|_| scalar()),
                    rot_quat: std::array::from_fn(|_| scalar()),
                    vel: std::array::from_fn(|_| scalar()),
                    ang_vel: std::array::from_fn(|_| scalar()),
                    steer_angle: scalar(),
                });
            }
            assert!(r.next().is_none(), "extra pose fields");
            frames.push(f);
        }
        assert_eq!(
            (frames.len(), poses.len()),
            (count, points),
            "incomplete trace"
        );
        Self {
            speed,
            radius,
            phase,
            frames,
            poses,
        }
    }
}

#[test]
fn burst_and_repeat_keep_the_same_frame_boundaries() {
    let pose = |tick: u32| VehicleMotion {
        stamp: VehicleStamp {
            tick,
            server_ms: u64::from(tick) * 40,
        },
        pos: [1.23, -4.56, 20.],
        rot_quat: [0., 0., 0.6, 0.8],
        vel: [1., 2., 3.],
        ang_vel: [0.5, 0.25, 0.125],
        steer_angle: -0.31,
    };
    let frame = |us, end| Frame {
        us,
        dt: 0.017,
        measured: us > 2_000_000,
        render_ms: us / 1000,
        interval_ms: 40,
        end,
    };
    let trace = Trace {
        speed: 20.,
        radius: 55.,
        phase: 3.,
        frames: vec![frame(1_990_000, 2), frame(2_007_000, 3)],
        poses: vec![pose(50), pose(51), pose(51)],
    };
    let mut out = Vec::new();
    trace.write(&mut out).unwrap();
    assert_eq!(Trace::read(std::str::from_utf8(&out).unwrap()), trace);
}

#[test]
#[should_panic(expected = "incomplete trace")]
fn truncated_file_cannot_pass_as_a_shorter_ride() {
    Trace::read("car-v1 20 55 3 2 3\n");
}
