use crate::ClockSyncController;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NetStats {
    pub rtt_ms: f64,
    pub jitter_ms: f64,
    pub loss_pct: f32,
    pub tx_kbps: f32,
    pub rx_kbps: f32,
    pub server_buf_depth: u8,
    pub target_buf_ticks: u32,
    pub time_scale: f64,
    pub interp_delay_ticks: f64,
    pub mispredictions_total: u64,
}

#[derive(Default)]
struct RollingBandwidth {
    buckets: [u32; 10],
    last_bucket: Option<u32>,
}

impl RollingBandwidth {
    fn advance_to(&mut self, now_ms: u32) -> usize {
        let cur = now_ms / 100;
        if let Some(prev) = self.last_bucket {
            let diff = cur.wrapping_sub(prev);
            if diff >= 10 {
                self.buckets = [0; 10];
            } else {
                for step in 1..=diff {
                    let idx = (prev.wrapping_add(step) % 10) as usize;
                    self.buckets[idx] = 0;
                }
            }
        }
        self.last_bucket = Some(cur);
        (cur % 10) as usize
    }

    fn record(&mut self, now_ms: u32, bytes: usize) {
        let idx = self.advance_to(now_ms);
        self.buckets[idx] = self.buckets[idx].saturating_add(bytes.min(u32::MAX as usize) as u32);
    }

    fn kbps(&mut self, now_ms: u32) -> f32 {
        self.advance_to(now_ms);
        let total: u32 = self.buckets.iter().copied().sum();
        (total as f32) / 1024.0
    }
}

/// Zero-allocation sliding-window network telemetry tracker for the F3 netgraph and E2E checks.
pub struct NetTelemetry {
    loss_ring: [bool; Self::LOSS_WINDOW],
    loss_cursor: usize,
    loss_count: usize,
    last_snapshot_tick: Option<u32>,
    tx_bw: RollingBandwidth,
    rx_bw: RollingBandwidth,
    mispredictions_total: u64,
}

impl Default for NetTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl NetTelemetry {
    const LOSS_WINDOW: usize = 64;

    pub fn new() -> Self {
        Self {
            loss_ring: [true; Self::LOSS_WINDOW],
            loss_cursor: 0,
            loss_count: 0,
            last_snapshot_tick: None,
            tx_bw: RollingBandwidth::default(),
            rx_bw: RollingBandwidth::default(),
            mispredictions_total: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn record_tx(&mut self, now_ms: u32, bytes: usize) {
        self.tx_bw.record(now_ms, bytes);
    }

    pub fn record_rx(&mut self, now_ms: u32, bytes: usize) {
        self.rx_bw.record(now_ms, bytes);
    }

    pub fn record_snapshot_tick(&mut self, server_tick: u32) {
        if let Some(prev) = self.last_snapshot_tick {
            if server_tick <= prev {
                return;
            }
            let gap = (server_tick - prev) as usize;
            let missed = gap.saturating_sub(1).min(Self::LOSS_WINDOW);
            for _ in 0..missed {
                self.push_loss_sample(false);
            }
        }
        self.push_loss_sample(true);
        self.last_snapshot_tick = Some(server_tick);
    }

    pub fn record_misprediction(&mut self) {
        self.mispredictions_total = self.mispredictions_total.saturating_add(1);
    }

    pub fn snapshot_stats(&mut self, now_ms: u32, clock: &ClockSyncController) -> NetStats {
        let loss_pct = if self.loss_count == 0 {
            0.0
        } else {
            let missed = self.loss_ring[..self.loss_count]
                .iter()
                .filter(|&&received| !received)
                .count();
            (missed as f32 / self.loss_count as f32) * 100.0
        };

        NetStats {
            rtt_ms: clock.rtt_ms(),
            jitter_ms: clock.jitter_ms(),
            loss_pct,
            tx_kbps: self.tx_bw.kbps(now_ms),
            rx_kbps: self.rx_bw.kbps(now_ms),
            server_buf_depth: clock.server_buffer_depth(),
            target_buf_ticks: clock.target_buffer_ticks(),
            time_scale: clock.desired_time_scale(),
            interp_delay_ticks: clock.interp_delay_ticks(),
            mispredictions_total: self.mispredictions_total,
        }
    }

    fn push_loss_sample(&mut self, received: bool) {
        self.loss_ring[self.loss_cursor] = received;
        self.loss_cursor = (self.loss_cursor + 1) % Self::LOSS_WINDOW;
        if self.loss_count < Self::LOSS_WINDOW {
            self.loss_count += 1;
        }
    }
}
