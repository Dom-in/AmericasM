//! Driver inputs on the wire: quantization, exact bytes, and what older decoders make of them.

use americasm_proto::{
    DecodedPacket, NetEntityId, PROTOCOL_VERSION, Packet, PacketHeader, PacketPayload, PlayerId,
    UnreliableMsg, VehicleInputs, VehicleState, append_compact_vehicle_state_wire,
    append_vehicle_inputs_ext, begin_compact_vehicle_snapshot, decode_packet, decode_packet_compat,
    encode_packet, finish_compact_snapshot_packet, header_flags, vehicle_inputs_ext_len,
};

fn header() -> PacketHeader {
    PacketHeader {
        version: PROTOCOL_VERSION,
        flags: header_flags::UNRELIABLE,
        seq: 1,
        ack: 0,
        ack_bits: 0,
    }
}

fn car(id: u32, inputs: Option<VehicleInputs>) -> VehicleState {
    VehicleState {
        net_id: NetEntityId(id),
        owner: PlayerId(7),
        seat_occupants: vec![(0, PlayerId(7))],
        inputs,
        ..VehicleState::default()
    }
}

fn local_packet(inputs: Option<VehicleInputs>) -> Vec<u8> {
    encode_packet(&Packet {
        header: header(),
        payload: PacketPayload::Unreliable(UnreliableMsg::LocalVehicleState(car(1, inputs))),
    })
    .unwrap()
}

fn compact_packet(cars: &[VehicleState], inputs: &[(u8, VehicleInputs)]) -> Vec<u8> {
    let mut wire = Vec::new();
    let count_at = begin_compact_vehicle_snapshot(header(), 5, &mut wire);
    for car in cars {
        append_compact_vehicle_state_wire(car, true, false, &mut wire).unwrap();
    }
    finish_compact_snapshot_packet(&mut wire, count_at, cars.len() as u8);
    append_vehicle_inputs_ext(inputs, &mut wire);
    wire
}

fn decoded_inputs(wire: &[u8]) -> Vec<Option<VehicleInputs>> {
    match decode_packet(wire).expect("decode").payload {
        PacketPayload::Unreliable(UnreliableMsg::VehicleSnapshot { vehicles, .. }) => {
            vehicles.iter().map(|v| v.inputs).collect()
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn inputs_quantize_within_half_a_step_and_clamp() {
    for i in -100..=100 {
        let v = i as f32 / 100.0;
        let q = VehicleInputs::from_f32(v, -v, v, -v);
        assert!((q.steer_f32() - v).abs() <= 0.5 / 127.0 + 1e-6);
        assert!((q.throttle_f32() + v).abs() <= 0.5 / 127.0 + 1e-6);
        assert!((q.brake_f32() - v.max(0.0)).abs() <= 0.5 / 255.0 + 1e-6);
        assert!((q.handbrake_f32() - (-v).max(0.0)).abs() <= 0.5 / 255.0 + 1e-6);
        assert_eq!(VehicleInputs::from_bytes(q.to_bytes()), q);
    }
    let over = VehicleInputs::from_f32(-9.0, 9.0, 9.0, -9.0);
    assert_eq!(over.to_bytes(), [0x81, 127, 255, 0]);
    let bad = VehicleInputs::from_f32(f32::NAN, f32::INFINITY, f32::NAN, f32::NEG_INFINITY);
    assert!(bad.is_neutral());
    // A byte no sender produces still stays in range.
    assert_eq!(
        VehicleInputs::from_bytes([0x80, 0x80, 0, 0]).steer_f32(),
        -1.0
    );
}

#[test]
fn small_noise_is_not_a_change_but_pressing_or_letting_go_is() {
    let at = |throttle, brake| VehicleInputs {
        throttle,
        brake,
        ..VehicleInputs::default()
    };
    assert!(!at(60, 0).differs_noticeably(at(60, 0)));
    assert!(!at(60, 0).differs_noticeably(at(67, 0)));
    assert!(at(60, 0).differs_noticeably(at(68, 0)));
    assert!(at(0, 1).differs_noticeably(at(0, 0)));
    assert!(at(0, 0).differs_noticeably(at(0, 1)));
    assert!(at(127, 0).differs_noticeably(at(-127, 0)));
}

#[test]
fn driver_update_appends_five_bytes_that_old_decoders_ignore() {
    let inputs = VehicleInputs::from_f32(-1.0, 1.0, 0.0, 1.0);
    let plain = local_packet(None);
    let wire = local_packet(Some(inputs));
    assert_eq!(
        wire[..plain.len()],
        plain[..],
        "the known fields do not move"
    );
    assert_eq!(wire[plain.len()..], [0xC1, 0x81, 0x7F, 0x00, 0xFF]);

    let Packet {
        payload: PacketPayload::Unreliable(UnreliableMsg::LocalVehicleState(got)),
        ..
    } = decode_packet(&wire).unwrap()
    else {
        panic!("wrong message");
    };
    assert_eq!(got.inputs, Some(inputs));

    // Bytes of some later extension are still skipped, and a cut one is an error.
    let mut other = plain.clone();
    other.extend([0xC2, 1, 2]);
    assert!(matches!(
        decode_packet_compat(&other),
        Ok(DecodedPacket::Known { trailing: 3, .. })
    ));
    assert!(decode_packet_compat(&wire[..wire.len() - 1]).is_err());
}

#[test]
fn compact_snapshot_inputs_find_their_records() {
    let cars = [car(1, None), car(2, None), car(3, None)];
    let a = VehicleInputs::from_f32(0.5, 1.0, 0.0, 0.0);
    let b = VehicleInputs::from_f32(0.0, 0.0, 1.0, 1.0);

    let bare = compact_packet(&cars, &[]);
    assert_eq!(decoded_inputs(&bare), [None; 3]);

    let wire = compact_packet(&cars, &[(0, a), (2, b)]);
    assert_eq!(wire[..bare.len()], bare[..]);
    assert_eq!(wire.len() - bare.len(), vehicle_inputs_ext_len(2));
    assert_eq!(wire[bare.len()..bare.len() + 3], [0xC1, 2, 0]);
    assert_eq!(decoded_inputs(&wire), [Some(a), None, Some(b)]);

    // An index past the records is skipped, a cut list is an error.
    assert_eq!(
        decoded_inputs(&compact_packet(&cars, &[(9, a), (1, b)])),
        [None, Some(b), None]
    );
    assert!(decode_packet_compat(&wire[..wire.len() - 1]).is_err());
}
