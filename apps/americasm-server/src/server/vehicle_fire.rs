use super::*;
use americasm_proto::vehicle_ext::veh_status::WRECKED;

const BURN_TIME: Duration = Duration::from_secs(5);

impl Server {
    pub(super) fn report_vehicle_fire(
        &mut self,
        sender: PlayerId,
        id: NetEntityId,
        burning: bool,
        now: Instant,
    ) {
        let Some(client) = self.clients.get(&sender) else {
            return;
        };
        if self.entity_authority.vehicle(id).is_none()
            || self.entity_authority.bucket_of(id) != client.routing_bucket
            || self.entity_authority.seat_occupant(id, 0) != Some(sender)
            || (burning
                && self
                    .vehicle_extended
                    .get(&id)
                    .is_some_and(|s| s.status & WRECKED != 0))
        {
            return;
        }
        // Packets are drained before timers. A late cancellation must not erase a due wreck.
        match self.vehicle_fire_deadlines.get(&id) {
            Some(deadline) if burning || now >= *deadline => return,
            None if !burning => return,
            _ => {}
        }
        if self.set_vehicle_fire(id, burning) {
            if burning {
                self.vehicle_fire_deadlines.insert(id, now + BURN_TIME);
            } else {
                self.vehicle_fire_deadlines.remove(&id);
            }
        }
    }

    fn set_vehicle_fire(&mut self, id: NetEntityId, burning: bool) -> bool {
        let Some(delta) = self.state_bags.try_apply_authoritative(
            BagTarget::Entity(id),
            "veh:burning",
            BagValue::Bool(burning),
            true,
        ) else {
            return false;
        };
        self.pending_state_bag_deltas
            .insert((delta.target, delta.key.clone()), delta);
        true
    }

    pub(super) fn tick_vehicle_fires(&mut self, now: Instant) {
        if self.vehicle_fire_deadlines.is_empty() {
            return;
        }
        let due: Vec<_> = self
            .vehicle_fire_deadlines
            .iter()
            .filter_map(|(&id, &deadline)| {
                let wrecked = self
                    .vehicle_extended
                    .get(&id)
                    .is_some_and(|s| s.status & WRECKED != 0);
                (now >= deadline || wrecked || self.entity_authority.vehicle(id).is_none())
                    .then_some(id)
            })
            .collect();
        for id in due {
            self.vehicle_fire_deadlines.remove(&id);
            if self.entity_authority.vehicle(id).is_none() {
                continue;
            }
            self.set_vehicle_fire(id, false);
            let state = self
                .vehicle_extended
                .entry(id)
                .or_insert_with(|| VehicleExtendedState::new(id));
            let previous = state.clone();
            state.status |= WRECKED;
            let Some(delta) = previous.diff(state) else {
                continue;
            };
            let payload = delta.encode();
            let bucket = self.entity_authority.bucket_of(id);
            let driver = self.entity_authority.seat_occupant(id, 0);
            let recipients: Vec<_> = self
                .clients
                .values()
                .filter(|client| {
                    client.routing_bucket == bucket
                        && client.uses_vehicle_extended()
                        && (Some(client.player_id) == driver
                            || client
                                .scoped_vehicles
                                .binary_search_by_key(&id.raw(), |&(entity, _)| entity)
                                .is_ok())
                })
                .map(|client| client.player_id)
                .collect();
            for peer in recipients {
                let _ = self.queue_client_reliable(
                    peer,
                    ReliableLane::Events,
                    ReliableMsg::NetEvent {
                        sender_id: PlayerId::NONE,
                        target: EventTarget::Player(peer),
                        name: EVENT_LMP3_VEHICLE_EXT.to_owned(),
                        payload: payload.clone(),
                    },
                    now,
                );
            }
        }
    }
}
