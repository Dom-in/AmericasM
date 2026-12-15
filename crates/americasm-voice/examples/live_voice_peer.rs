//! Scripted voice peer for live checks with a real game client: joins a server, stands far away
//! and talks without pause (a 440 Hz Opus tone, 20 ms frames). It talks on the radio channel its
//! `voice:radio_freq` bag names, otherwise on proximity, so the server decides who hears it
//! (radio, phone call or nobody). It prints every change of its own voice bags.
//!
//! An optional fourth argument `x,y,z` places it there instead, for example next to the game
//! player for the proximity levels.
//!
//!   cargo run -p americasm-voice --example live_voice_peer -- 127.0.0.1:30240 120 VoicePeer

use std::time::{Duration, Instant};

use americasm_proto::{
    BagTarget, BagValue, ClientTransport, ConnectionStatus, PlayerIdentity, PlayerState,
    VoiceFrame, VoiceRange,
};
use americasm_voice::{OPUS_FRAME_SAMPLES, OpusVoiceCodec, VoiceCodec};

fn bag_int(client: &ClientTransport, key: &str) -> i64 {
    let Some(me) = client.local_player_id() else {
        return 0;
    };
    match client.state_bags().get(BagTarget::Player(me), key) {
        Some(BagValue::Int(v)) => *v,
        Some(BagValue::Float(f)) => *f as i64,
        _ => 0,
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let server = args.next().unwrap_or_else(|| "127.0.0.1:30240".to_owned());
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(120);
    let nick = args.next().unwrap_or_else(|| "VoicePeer".to_owned());
    let pos = args
        .next()
        .and_then(|s| {
            let v: Vec<f32> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            (v.len() == 3).then(|| [v[0], v[1], v[2]])
        })
        .unwrap_or([-3_000.0, -3_000.0, 30.0]);

    let mut client = ClientTransport::new();
    client.set_identity(PlayerIdentity::generate().expect("identity"));
    client.connect(&server, &nick, 0).expect("connect");
    let start = Instant::now();
    let deadline = start + Duration::from_secs(secs);
    let mut codec = OpusVoiceCodec::new_voip();
    let mut phase = 0.0f32;
    let mut seq = 0u32;
    let mut next_frame = Instant::now();
    let mut next_state = Instant::now();
    let mut last = (-1i64, -1i64);
    let mut sent = 0u64;
    let mut heard = 0u64;
    let mut connected_logged = false;

    while Instant::now() < deadline {
        let _ = client.poll();
        heard += client.drain_voice_frames().len() as u64;
        if client.status() != ConnectionStatus::Connected {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let Some(me) = client.local_player_id() else {
            continue;
        };
        if !connected_logged {
            connected_logged = true;
            println!("[peer] t={:.1}s connected as #{}", start.elapsed().as_secs_f32(), me.0);
        }
        let now = Instant::now();
        if now >= next_state {
            next_state = now + Duration::from_millis(100);
            let _ = client.send_local_state(&PlayerState {
                player_id: me,
                pos,
                ..PlayerState::default()
            });
        }
        let bags = (bag_int(&client, "voice:call"), bag_int(&client, "voice:radio_freq"));
        if bags != last {
            last = bags;
            println!(
                "[peer] t={:.1}s voice:call={} voice:radio_freq={}",
                start.elapsed().as_secs_f32(),
                bags.0,
                bags.1
            );
        }
        while now >= next_frame {
            next_frame += Duration::from_millis(20);
            let pcm: Vec<i16> = (0..OPUS_FRAME_SAMPLES)
                .map(|_| {
                    phase = (phase + 440.0 / 48_000.0).fract();
                    ((phase * std::f32::consts::TAU).sin() * 6_000.0) as i16
                })
                .collect();
            let data = codec.encode(&pcm).expect("opus encode");
            seq = seq.wrapping_add(1);
            let frame = VoiceFrame {
                speaker_id: me,
                seq,
                codec_id: codec.codec_id(),
                sample_rate: codec.sample_rate(),
                channels: 1,
                range: VoiceRange::Normal,
                radio_freq: u32::try_from(bags.1).unwrap_or(0),
                data,
            };
            if client.send_voice_frame(&frame).is_ok() {
                sent += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    println!("[peer] done: sent={sent} frames, heard={heard} frames");
    client.disconnect("voice check done");
}
