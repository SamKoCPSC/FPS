use std::collections::BTreeMap;

use crate::PlayerInputCmd;

/// Per-peer authoritative input queue that deduplicates redundant bundles, absorbs reordering,
/// bounds queue depth, and tracks latest client timestamp + starvation count.
pub struct ServerInputBuffer {
    queue: BTreeMap<u32, PlayerInputCmd>,
    max_queued: usize,
    last_consumed_tick: Option<u32>,
    last_client_time_ms: u32,
    starvation_count: u32,
    starved_ticks_since_last: u32,
    awaiting_first_input: bool,
}

impl ServerInputBuffer {
    pub const DEFAULT_MAX_QUEUED: usize = 12;
    pub const MAX_FUTURE_TICK_JUMP: u32 = 32;

    pub fn new(max_queued: usize) -> Self {
        Self {
            queue: BTreeMap::new(),
            max_queued: max_queued.max(1),
            last_consumed_tick: None,
            last_client_time_ms: 0,
            starvation_count: 0,
            starved_ticks_since_last: 0,
            awaiting_first_input: true,
        }
    }

    pub fn count_new_ticks(&self, commands: &[PlayerInputCmd]) -> usize {
        let mut seen = [0u32; 4];
        let mut seen_len = 0usize;
        let mut count = 0usize;
        for &cmd in commands {
            if !self.is_tick_acceptable(cmd.tick) || self.queue.contains_key(&cmd.tick) {
                continue;
            }
            if seen[..seen_len].contains(&cmd.tick) {
                continue;
            }
            if seen_len < seen.len() {
                seen[seen_len] = cmd.tick;
                seen_len += 1;
            }
            count += 1;
        }
        count
    }

    pub fn ingest_bundle(&mut self, client_send_time_ms: u32, commands: &[PlayerInputCmd]) {
        if client_send_time_ms != 0
            && (self.last_client_time_ms == 0
                || client_send_time_ms.wrapping_sub(self.last_client_time_ms) < 0x8000_0000)
        {
            self.last_client_time_ms = client_send_time_ms;
        }

        for &cmd in commands {
            if !self.is_tick_acceptable(cmd.tick) {
                continue;
            }
            self.queue.entry(cmd.tick).or_insert(cmd);
        }

        while self.queue.len() > self.max_queued {
            if let Some((dropped_tick, _)) = self.queue.pop_first() {
                self.last_consumed_tick = Some(
                    self.last_consumed_tick
                        .map_or(dropped_tick, |prev| prev.max(dropped_tick)),
                );
                self.starved_ticks_since_last = 0;
            }
        }
    }

    fn is_tick_acceptable(&self, tick: u32) -> bool {
        if let Some(last) = self.last_consumed_tick {
            let max_allowed = last
                .saturating_add(self.starved_ticks_since_last)
                .saturating_add(Self::MAX_FUTURE_TICK_JUMP);
            tick > last && tick <= max_allowed
        } else if let Some(&min_queued) = self.queue.keys().next() {
            tick <= min_queued.saturating_add(Self::MAX_FUTURE_TICK_JUMP)
        } else {
            true
        }
    }

    pub fn pop_next(&mut self) -> Option<PlayerInputCmd> {
        if let Some((tick, cmd)) = self.queue.pop_first() {
            self.last_consumed_tick = Some(tick);
            self.starved_ticks_since_last = 0;
            self.awaiting_first_input = false;
            Some(cmd)
        } else {
            if self.last_consumed_tick.is_some() {
                self.starved_ticks_since_last = self.starved_ticks_since_last.saturating_add(1);
                if !self.awaiting_first_input {
                    self.starvation_count = self.starvation_count.saturating_add(1);
                }
            }
            None
        }
    }

    pub fn buffered_len(&self) -> u8 {
        self.queue.len().min(usize::from(u8::MAX)) as u8
    }

    pub fn last_client_time_ms(&self) -> u32 {
        self.last_client_time_ms
    }

    pub fn starvation_count(&self) -> u32 {
        self.starvation_count
    }

    /// Clears queued pre-death inputs on kill, advancing `last_consumed_tick` past discarded
    /// queued commands so late pre-death bundles cannot replay on respawn, while preserving
    /// `starved_ticks_since_last` and cumulative `starvation_count`.
    pub fn clear_pending(&mut self) {
        if let Some(&highest_queued) = self.queue.keys().next_back() {
            self.last_consumed_tick = Some(
                self.last_consumed_tick
                    .map_or(highest_queued, |prev| prev.max(highest_queued)),
            );
        }
        self.queue.clear();
        self.last_client_time_ms = 0;
        self.awaiting_first_input = true;
    }

    /// Advances one dead server tick without counting starvation while preserving and growing
    /// blackout recovery headroom in case the client missed death snapshots.
    pub fn advance_dead_tick(&mut self) {
        self.clear_pending();
        if self.last_consumed_tick.is_some() {
            self.starved_ticks_since_last = self.starved_ticks_since_last.saturating_add(1);
        }
    }
}
