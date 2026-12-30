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
        }
    }

    pub fn ingest_bundle(&mut self, client_send_time_ms: u32, commands: &[PlayerInputCmd]) {
        if client_send_time_ms != 0
            && (self.last_client_time_ms == 0
                || client_send_time_ms.wrapping_sub(self.last_client_time_ms) < 0x8000_0000)
        {
            self.last_client_time_ms = client_send_time_ms;
        }

        for &cmd in commands {
            if let Some(last) = self.last_consumed_tick {
                if cmd.tick <= last || cmd.tick > last.saturating_add(Self::MAX_FUTURE_TICK_JUMP) {
                    continue;
                }
            } else if let Some(&min_queued) = self.queue.keys().next()
                && cmd.tick > min_queued.saturating_add(Self::MAX_FUTURE_TICK_JUMP)
            {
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
            }
        }
    }

    pub fn pop_next(&mut self) -> Option<PlayerInputCmd> {
        if let Some((tick, cmd)) = self.queue.pop_first() {
            self.last_consumed_tick = Some(tick);
            Some(cmd)
        } else {
            if self.last_consumed_tick.is_some() {
                self.starvation_count = self.starvation_count.saturating_add(1);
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

    pub fn clear(&mut self) {
        self.queue.clear();
        self.last_consumed_tick = None;
        self.last_client_time_ms = 0;
        self.starvation_count = 0;
    }
}
