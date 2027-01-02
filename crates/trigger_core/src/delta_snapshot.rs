use std::collections::{BTreeMap, VecDeque};
use std::f32::consts::PI;

use crate::protocol::Cursor;
use crate::{
    ABILITY_PHASE_ACTIVE, AbilityId, AbilitySnapshotState, CharacterId, DecodeError,
    PlayerSnapshot, StanceKind, StanceSnapshotState, Vec3, WEAPON_PHASE_HOLSTERING, WeaponId,
    WeaponSnapshotState, WorldSnapshot, wrap_angle,
};

const POS_SCALE: f32 = 250.0; // 4 mm resolution, ±131.068 m range
const VEL_SCALE: f32 = 100.0; // 0.01 m/s resolution, ±327.67 m/s range
const YAW_SCALE: f32 = 32_767.0 / PI;
const PITCH_SCALE: f32 = 32_767.0 / (PI * 0.5);

const MASK_LAST_INPUT: u16 = 1 << 0;
const MASK_POS: u16 = 1 << 1;
const MASK_VEL: u16 = 1 << 2;
const MASK_LOOK: u16 = 1 << 3;
const MASK_FLAGS: u16 = 1 << 4;
const MASK_HEALTH: u16 = 1 << 5;
const MASK_KILLS_DEATHS: u16 = 1 << 6;
const MASK_BUF_DEPTH: u16 = 1 << 7;
const MASK_ECHO_TIME: u16 = 1 << 8;
const MASK_WEAPON: u16 = 1 << 9;
const MASK_ABILITY: u16 = 1 << 10;
const MASK_STANCE: u16 = 1 << 11;
const MASK_CHARACTER: u16 = 1 << 12;
const MASK_ALL: u16 = 0x1FFF;

const FLAG_GROUNDED: u8 = 1 << 0;
const FLAG_ALIVE: u8 = 1 << 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct QuantizedPlayer {
    last_processed_input_tick: u32,
    pos: [i16; 3],
    vel: [i16; 3],
    yaw: i16,
    pitch: i16,
    flags: u8,
    health: i16,
    kills: u16,
    deaths: u16,
    server_input_buffer_depth: u8,
    echoed_client_time_ms: u32,
    weapon: WeaponSnapshotState,
    ability: AbilitySnapshotState,
    stance: StanceSnapshotState,
    character_id: CharacterId,
}

impl QuantizedPlayer {
    fn from_snapshot(s: &PlayerSnapshot) -> Option<Self> {
        if !s.position.is_finite()
            || !s.velocity.is_finite()
            || !s.yaw.is_finite()
            || !s.pitch.is_finite()
        {
            return None;
        }
        let flags = (u8::from(s.is_grounded) * FLAG_GROUNDED) | (u8::from(s.is_alive) * FLAG_ALIVE);
        Some(Self {
            last_processed_input_tick: s.last_processed_input_tick,
            pos: [
                quantize_i16(s.position.x, POS_SCALE),
                quantize_i16(s.position.y, POS_SCALE),
                quantize_i16(s.position.z, POS_SCALE),
            ],
            vel: [
                quantize_i16(s.velocity.x, VEL_SCALE),
                quantize_i16(s.velocity.y, VEL_SCALE),
                quantize_i16(s.velocity.z, VEL_SCALE),
            ],
            yaw: quantize_i16(wrap_angle(s.yaw), YAW_SCALE),
            pitch: quantize_i16(s.pitch.clamp(-PI * 0.5, PI * 0.5), PITCH_SCALE),
            flags,
            health: s.health.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            kills: s.kills.clamp(0, i32::from(u16::MAX)) as u16,
            deaths: s.deaths.clamp(0, i32::from(u16::MAX)) as u16,
            server_input_buffer_depth: s.server_input_buffer_depth,
            echoed_client_time_ms: s.echoed_client_time_ms,
            weapon: s.weapon,
            ability: s.ability,
            stance: s.stance,
            character_id: s.character_id,
        })
    }

    fn to_snapshot(self, peer_id: i64, server_tick: u32) -> PlayerSnapshot {
        PlayerSnapshot {
            peer_id,
            server_tick,
            last_processed_input_tick: self.last_processed_input_tick,
            position: Vec3::new(
                f32::from(self.pos[0]) / POS_SCALE,
                f32::from(self.pos[1]) / POS_SCALE,
                f32::from(self.pos[2]) / POS_SCALE,
            ),
            velocity: Vec3::new(
                f32::from(self.vel[0]) / VEL_SCALE,
                f32::from(self.vel[1]) / VEL_SCALE,
                f32::from(self.vel[2]) / VEL_SCALE,
            ),
            yaw: f32::from(self.yaw) / YAW_SCALE,
            pitch: f32::from(self.pitch) / PITCH_SCALE,
            is_grounded: (self.flags & FLAG_GROUNDED) != 0,
            health: i32::from(self.health),
            is_alive: (self.flags & FLAG_ALIVE) != 0,
            kills: i32::from(self.kills),
            deaths: i32::from(self.deaths),
            server_input_buffer_depth: self.server_input_buffer_depth,
            echoed_client_time_ms: self.echoed_client_time_ms,
            weapon: self.weapon,
            ability: self.ability,
            stance: self.stance,
            character_id: self.character_id,
        }
    }

    fn diff_mask(&self, base: &Self) -> u16 {
        let mut mask = 0u16;
        if self.last_processed_input_tick != base.last_processed_input_tick {
            mask |= MASK_LAST_INPUT;
        }
        if self.pos != base.pos {
            mask |= MASK_POS;
        }
        if self.vel != base.vel {
            mask |= MASK_VEL;
        }
        if self.yaw != base.yaw || self.pitch != base.pitch {
            mask |= MASK_LOOK;
        }
        if self.flags != base.flags {
            mask |= MASK_FLAGS;
        }
        if self.health != base.health {
            mask |= MASK_HEALTH;
        }
        if self.kills != base.kills || self.deaths != base.deaths {
            mask |= MASK_KILLS_DEATHS;
        }
        if self.server_input_buffer_depth != base.server_input_buffer_depth {
            mask |= MASK_BUF_DEPTH;
        }
        if self.echoed_client_time_ms != base.echoed_client_time_ms {
            mask |= MASK_ECHO_TIME;
        }
        if self.weapon != base.weapon {
            mask |= MASK_WEAPON;
        }
        if self.ability != base.ability {
            mask |= MASK_ABILITY;
        }
        if self.stance != base.stance {
            mask |= MASK_STANCE;
        }
        if self.character_id != base.character_id {
            mask |= MASK_CHARACTER;
        }
        mask
    }

    fn write_fields(&self, mask: u16, out: &mut Vec<u8>) {
        if (mask & MASK_LAST_INPUT) != 0 {
            out.extend_from_slice(&self.last_processed_input_tick.to_le_bytes());
        }
        if (mask & MASK_POS) != 0 {
            for axis in self.pos {
                out.extend_from_slice(&axis.to_le_bytes());
            }
        }
        if (mask & MASK_VEL) != 0 {
            for axis in self.vel {
                out.extend_from_slice(&axis.to_le_bytes());
            }
        }
        if (mask & MASK_LOOK) != 0 {
            out.extend_from_slice(&self.yaw.to_le_bytes());
            out.extend_from_slice(&self.pitch.to_le_bytes());
        }
        if (mask & MASK_FLAGS) != 0 {
            out.push(self.flags);
        }
        if (mask & MASK_HEALTH) != 0 {
            out.extend_from_slice(&self.health.to_le_bytes());
        }
        if (mask & MASK_KILLS_DEATHS) != 0 {
            out.extend_from_slice(&self.kills.to_le_bytes());
            out.extend_from_slice(&self.deaths.to_le_bytes());
        }
        if (mask & MASK_BUF_DEPTH) != 0 {
            out.push(self.server_input_buffer_depth);
        }
        if (mask & MASK_ECHO_TIME) != 0 {
            out.extend_from_slice(&self.echoed_client_time_ms.to_le_bytes());
        }
        if (mask & MASK_WEAPON) != 0 {
            out.push(self.weapon.weapon_id.as_u8());
            out.push(self.weapon.active_slot);
            out.push(self.weapon.ammo_in_mag);
            out.extend_from_slice(&self.weapon.ammo_reserve.to_le_bytes());
            out.push(self.weapon.phase_kind);
            out.push(self.weapon.phase_ticks_left);
            out.push(self.weapon.ads_q);
        }
        if (mask & MASK_ABILITY) != 0 {
            out.push(self.ability.ability_id.as_u8());
            out.push(self.ability.phase_kind);
            out.push(self.ability.charges);
            out.extend_from_slice(&self.ability.cooldown_ticks_left.to_le_bytes());
        }
        if (mask & MASK_STANCE) != 0 {
            out.push(self.stance.stance.as_u8());
            out.push(self.stance.slide_ticks_left);
            out.push(self.stance.slide_cooldown_ticks);
            out.push(self.stance.melee_cooldown_ticks);
            out.push(self.stance.lean_i8 as u8);
            out.push(self.stance.air_jumps_used);
            out.push(self.stance.wall_jumps_used);
            out.push(self.stance.wall_run_side as u8);
        }
        if (mask & MASK_CHARACTER) != 0 {
            out.push(self.character_id.as_u8());
        }
    }

    fn read_fields(&mut self, mask: u16, cur: &mut Cursor<'_>) -> Result<(), DecodeError> {
        if (mask & MASK_LAST_INPUT) != 0 {
            self.last_processed_input_tick = cur.read_u32()?;
        }
        if (mask & MASK_POS) != 0 {
            self.pos = [cur.read_i16()?, cur.read_i16()?, cur.read_i16()?];
        }
        if (mask & MASK_VEL) != 0 {
            self.vel = [cur.read_i16()?, cur.read_i16()?, cur.read_i16()?];
        }
        if (mask & MASK_LOOK) != 0 {
            self.yaw = cur.read_i16()?;
            self.pitch = cur.read_i16()?;
        }
        if (mask & MASK_FLAGS) != 0 {
            self.flags = cur.read_u8()? & (FLAG_GROUNDED | FLAG_ALIVE);
        }
        if (mask & MASK_HEALTH) != 0 {
            self.health = cur.read_i16()?;
        }
        if (mask & MASK_KILLS_DEATHS) != 0 {
            self.kills = cur.read_u16()?;
            self.deaths = cur.read_u16()?;
        }
        if (mask & MASK_BUF_DEPTH) != 0 {
            self.server_input_buffer_depth = cur.read_u8()?;
        }
        if (mask & MASK_ECHO_TIME) != 0 {
            self.echoed_client_time_ms = cur.read_u32()?;
        }
        if (mask & MASK_WEAPON) != 0 {
            let weapon_id = WeaponId::from_u8(cur.read_u8()?);
            let active_slot = cur.read_u8()?;
            let ammo_in_mag = cur.read_u8()?;
            let ammo_reserve = cur.read_u16()?;
            let phase_kind = cur.read_u8()?;
            if phase_kind > WEAPON_PHASE_HOLSTERING {
                return Err(DecodeError::InvalidEnumValue(phase_kind));
            }
            let phase_ticks_left = cur.read_u8()?;
            let ads_q = cur.read_u8()?;
            self.weapon = WeaponSnapshotState {
                weapon_id,
                active_slot,
                ammo_in_mag,
                ammo_reserve,
                phase_kind,
                phase_ticks_left,
                ads_q,
            };
        }
        if (mask & MASK_ABILITY) != 0 {
            let ability_id = AbilityId::from_u8(cur.read_u8()?);
            let phase_kind = cur.read_u8()?;
            if phase_kind > ABILITY_PHASE_ACTIVE {
                return Err(DecodeError::InvalidEnumValue(phase_kind));
            }
            let charges = cur.read_u8()?;
            let cooldown_ticks_left = cur.read_u16()?;
            self.ability = AbilitySnapshotState {
                ability_id,
                phase_kind,
                charges,
                cooldown_ticks_left,
            };
        }
        if (mask & MASK_STANCE) != 0 {
            let raw_stance = cur.read_u8()?;
            let stance = StanceKind::try_from_u8(raw_stance)
                .ok_or(DecodeError::InvalidEnumValue(raw_stance))?;
            let slide_ticks_left = cur.read_u8()?;
            let slide_cooldown_ticks = cur.read_u8()?;
            let melee_cooldown_ticks = cur.read_u8()?;
            let lean_i8 = cur.read_u8()? as i8;
            if !(-100..=100).contains(&lean_i8) {
                return Err(DecodeError::InvalidEnumValue(lean_i8 as u8));
            }
            let air_jumps_used = cur.read_u8()?;
            if air_jumps_used > crate::MAX_AIR_JUMPS_CAP {
                return Err(DecodeError::InvalidEnumValue(air_jumps_used));
            }
            let wall_jumps_used = cur.read_u8()?;
            if wall_jumps_used > crate::MAX_WALL_JUMPS_CAP {
                return Err(DecodeError::InvalidEnumValue(wall_jumps_used));
            }
            let wall_run_side = cur.read_u8()? as i8;
            if !(-1..=1).contains(&wall_run_side) {
                return Err(DecodeError::InvalidEnumValue(wall_run_side as u8));
            }
            self.stance = StanceSnapshotState {
                stance,
                slide_ticks_left,
                slide_cooldown_ticks,
                melee_cooldown_ticks,
                lean_i8,
                air_jumps_used,
                wall_jumps_used,
                wall_run_side,
            };
        }
        if (mask & MASK_CHARACTER) != 0 {
            self.character_id = CharacterId::from_u8(cur.read_u8()?);
        }
        Ok(())
    }
}

/// Fixed-point quantized + per-peer baseline delta snapshot ring buffer.
/// Stores bit-for-bit identical quantized states on both server and client to prevent drift.
pub struct SnapshotHistory {
    entries: VecDeque<(u32, BTreeMap<i64, QuantizedPlayer>)>,
    max_entries: usize,
}

impl SnapshotHistory {
    pub const DEFAULT_CAPACITY: usize = 32;
    const HEADER_SIZE: usize = 11; // server_tick (4) + baseline_tick (4) + removed_count (1) + changed_count (2)

    pub fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(2);
        Self {
            entries: VecDeque::with_capacity(cap),
            max_entries: cap,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Quantizes and records a server snapshot so subsequent per-peer deltas match client baselines exactly.
    pub fn record_server_snapshot(&mut self, server_tick: u32, players: &[PlayerSnapshot]) {
        let mut map = BTreeMap::new();
        for snap in players {
            if let Some(q) = QuantizedPlayer::from_snapshot(snap) {
                map.insert(snap.peer_id, q);
            }
        }
        self.push_entry(server_tick, map);
    }

    /// Encodes `server_tick` for a peer whose latest acknowledged snapshot is `acked_server_tick`.
    /// Falls back automatically to a full baseline (`baseline_tick = 0`) when the ACK is missing or evicted.
    pub fn encode_for_peer(&self, server_tick: u32, acked_server_tick: u32) -> Vec<u8> {
        let Some(current) = self.find_tick(server_tick) else {
            return Vec::new();
        };

        let baseline = if acked_server_tick != 0 && acked_server_tick < server_tick {
            self.find_tick(acked_server_tick)
        } else {
            None
        };

        let (baseline_tick, removed, changed): (u32, Vec<i64>, Vec<(i64, u16, QuantizedPlayer)>) =
            match baseline {
                Some(base) => {
                    let removed = base
                        .keys()
                        .copied()
                        .filter(|id| !current.contains_key(id))
                        .collect();
                    let changed = current
                        .iter()
                        .filter_map(|(&id, &cur)| {
                            let mask = match base.get(&id) {
                                Some(prev) => cur.diff_mask(prev),
                                None => MASK_ALL,
                            };
                            (mask != 0).then_some((id, mask, cur))
                        })
                        .collect();
                    (acked_server_tick, removed, changed)
                }
                None => {
                    let all = current
                        .iter()
                        .map(|(&id, &cur)| (id, MASK_ALL, cur))
                        .collect();
                    (0, Vec::new(), all)
                }
            };

        let mut out = Vec::with_capacity(
            Self::HEADER_SIZE + removed.len() * 8 + changed.len() * 24,
        );
        out.extend_from_slice(&server_tick.to_le_bytes());
        out.extend_from_slice(&baseline_tick.to_le_bytes());
        out.push(removed.len().min(usize::from(u8::MAX)) as u8);
        out.extend_from_slice(&(changed.len().min(usize::from(u16::MAX)) as u16).to_le_bytes());

        for id in removed.into_iter().take(usize::from(u8::MAX)) {
            out.extend_from_slice(&id.to_le_bytes());
        }
        for (id, mask, q) in changed.into_iter().take(usize::from(u16::MAX)) {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&mask.to_le_bytes());
            q.write_fields(mask, &mut out);
        }
        out
    }

    /// Decodes a baseline or delta snapshot against client history.
    /// Returns `Ok(None)` when a delta references an unknown/evicted `baseline_tick` (caller ignores
    /// it and awaits automatic server full-baseline fallback).
    pub fn decode_and_apply(&mut self, bytes: &[u8]) -> Result<Option<WorldSnapshot>, DecodeError> {
        self.decode_and_apply_min_tick(bytes, 0)
    }

    /// Decodes a delta/keyframe snapshot only if `server_tick > min_server_tick`, preventing stale
    /// in-flight packets from before a live `MapChange` from polluting the snapshot history.
    pub fn decode_and_apply_min_tick(
        &mut self,
        bytes: &[u8],
        min_server_tick: u32,
    ) -> Result<Option<WorldSnapshot>, DecodeError> {
        if bytes.len() < Self::HEADER_SIZE {
            return Err(DecodeError::InvalidLength {
                expected: Self::HEADER_SIZE,
                actual: bytes.len(),
            });
        }

        let mut cur = Cursor::new(bytes);
        let server_tick = cur.read_u32()?;
        let baseline_tick = cur.read_u32()?;
        let removed_count = usize::from(cur.read_u8()?);
        let changed_count = usize::from(cur.read_u16()?);

        if server_tick <= min_server_tick {
            return Ok(None);
        }

        let mut state = if baseline_tick == 0 {
            BTreeMap::new()
        } else {
            let Some(base) = self.find_tick(baseline_tick) else {
                return Ok(None);
            };
            base.clone()
        };

        for _ in 0..removed_count {
            let peer_id = cur.read_i64()?;
            state.remove(&peer_id);
        }

        for _ in 0..changed_count {
            let peer_id = cur.read_i64()?;
            let mask = cur.read_u16()?;
            if (mask & !MASK_ALL) != 0 {
                return Err(DecodeError::InvalidLength {
                    expected: usize::from(MASK_ALL),
                    actual: usize::from(mask),
                });
            }
            let entry = match state.get_mut(&peer_id) {
                Some(existing) => existing,
                None => {
                    if mask != MASK_ALL {
                        return Err(DecodeError::InvalidLength {
                            expected: usize::from(MASK_ALL),
                            actual: usize::from(mask),
                        });
                    }
                    state.entry(peer_id).or_default()
                }
            };
            entry.read_fields(mask, &mut cur)?;
        }

        cur.finish()?;

        let players: Vec<PlayerSnapshot> = state
            .iter()
            .map(|(&peer_id, &q)| q.to_snapshot(peer_id, server_tick))
            .collect();
        self.push_entry(server_tick, state);

        Ok(Some(WorldSnapshot {
            server_tick,
            players,
        }))
    }

    fn find_tick(&self, tick: u32) -> Option<&BTreeMap<i64, QuantizedPlayer>> {
        self.entries
            .iter()
            .rev()
            .find(|(t, _)| *t == tick)
            .map(|(_, map)| map)
    }

    fn push_entry(&mut self, server_tick: u32, map: BTreeMap<i64, QuantizedPlayer>) {
        if let Some((last_tick, last_map)) = self.entries.back_mut()
            && *last_tick == server_tick
        {
            *last_map = map;
            return;
        }
        self.entries.push_back((server_tick, map));
        while self.entries.len() > self.max_entries {
            self.entries.pop_front();
        }
    }
}

#[inline]
fn quantize_i16(val: f32, scale: f32) -> i16 {
    (val * scale)
        .round()
        .clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
}
