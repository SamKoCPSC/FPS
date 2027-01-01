use crate::SimConfig;

/// Adaptive client clock-sync controller (fractional tick accumulator pacing) and dynamic
/// remote snapshot interpolation delay estimator.
pub struct ClockSyncController {
    config: SimConfig,
    last_echoed_client_time_ms: Option<u32>,
    last_snapshot_arrival_ms: Option<u32>,
    last_snapshot_server_tick: Option<u32>,
    has_rtt_sample: bool,
    rtt_ms: f64,
    jitter_ms: f64,
    snapshot_jitter_ms: f64,
    ema_buffer_error: f64,
    server_buffer_depth: u8,
    target_buffer_ticks: u32,
    time_scale: f64,
    tick_accumulator: f64,
    interp_delay_ticks: f64,
}

impl ClockSyncController {
    const MAX_VALID_SAMPLE_MS: u32 = 5_000;
    const BUFFER_DEADBAND_TICKS: f64 = 0.5;
    const PROPORTIONAL_GAIN: f64 = 0.015;
    const INTERP_EXPAND_SLEW: f64 = 0.35;
    const INTERP_SHRINK_SLEW: f64 = 0.15;

    pub fn new(config: SimConfig) -> Self {
        Self {
            interp_delay_ticks: f64::from(config.interp_delay_ticks)
                .clamp(config.min_interp_delay_ticks, config.max_interp_delay_ticks),
            target_buffer_ticks: config.min_input_buffer_ticks,
            config,
            last_echoed_client_time_ms: None,
            last_snapshot_arrival_ms: None,
            last_snapshot_server_tick: None,
            has_rtt_sample: false,
            rtt_ms: 0.0,
            jitter_ms: 0.0,
            snapshot_jitter_ms: 0.0,
            ema_buffer_error: 0.0,
            server_buffer_depth: 0,
            time_scale: 1.0,
            tick_accumulator: 0.0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.config);
    }

    pub fn on_snapshot(
        &mut self,
        now_ms: u32,
        server_tick: u32,
        echoed_client_time_ms: u32,
        server_buf_depth: u8,
        is_local_alive: bool,
    ) {
        let tick_ms = 1000.0 / f64::from(self.config.tick_rate);

        // 1. Update dynamic remote interpolation delay from snapshot arrival jitter.
        if let (Some(prev_ms), Some(prev_tick)) =
            (self.last_snapshot_arrival_ms, self.last_snapshot_server_tick)
            && server_tick > prev_tick
        {
            let actual_dt_ms = now_ms.wrapping_sub(prev_ms);
            if actual_dt_ms <= Self::MAX_VALID_SAMPLE_MS {
                let expected_dt_ms = f64::from(server_tick - prev_tick) * tick_ms;
                let dev_ms = (f64::from(actual_dt_ms) - expected_dt_ms).abs();
                self.snapshot_jitter_ms += (dev_ms - self.snapshot_jitter_ms) * 0.125;

                let target_interp = (self.config.min_interp_delay_ticks
                    + (2.0 * self.snapshot_jitter_ms / tick_ms))
                    .clamp(
                        self.config.min_interp_delay_ticks,
                        self.config.max_interp_delay_ticks,
                    );
                if target_interp > self.interp_delay_ticks {
                    self.interp_delay_ticks =
                        (self.interp_delay_ticks + Self::INTERP_EXPAND_SLEW).min(target_interp);
                } else {
                    self.interp_delay_ticks =
                        (self.interp_delay_ticks - Self::INTERP_SHRINK_SLEW).max(target_interp);
                }
            }
        }
        self.last_snapshot_arrival_ms = Some(now_ms);
        self.last_snapshot_server_tick = Some(server_tick);

        // 2. While dead, clients pause input sending; keep pacing neutral at 1.0.
        if !is_local_alive {
            self.server_buffer_depth = server_buf_depth;
            self.ema_buffer_error = 0.0;
            self.time_scale = 1.0;
            self.tick_accumulator = 0.0;
            return;
        }

        // 3. Only update RTT / clock-sync when a fresh echoed client timestamp arrives.
        if echoed_client_time_ms == 0
            || self.last_echoed_client_time_ms == Some(echoed_client_time_ms)
        {
            return;
        }
        self.last_echoed_client_time_ms = Some(echoed_client_time_ms);

        let sample_rtt_u32 = now_ms.wrapping_sub(echoed_client_time_ms);
        if sample_rtt_u32 <= Self::MAX_VALID_SAMPLE_MS {
            let sample_rtt = f64::from(sample_rtt_u32);
            if !self.has_rtt_sample {
                self.rtt_ms = sample_rtt;
                self.has_rtt_sample = true;
            } else {
                let rtt_diff = (sample_rtt - self.rtt_ms).abs();
                self.jitter_ms += (rtt_diff - self.jitter_ms) * 0.15;
                self.rtt_ms += (sample_rtt - self.rtt_ms) * 0.15;
            }
        }

        self.server_buffer_depth = server_buf_depth;
        let jitter_ticks = (self.jitter_ms / tick_ms).round().max(0.0) as u32;
        self.target_buffer_ticks = (self.config.min_input_buffer_ticks.saturating_add(jitter_ticks))
            .clamp(
                self.config.min_input_buffer_ticks,
                self.config.max_input_buffer_ticks,
            );

        let err = f64::from(server_buf_depth) - f64::from(self.target_buffer_ticks);
        self.ema_buffer_error += (err - self.ema_buffer_error) * 0.25;

        if self.ema_buffer_error.abs() <= Self::BUFFER_DEADBAND_TICKS {
            self.time_scale = 1.0;
        } else {
            let excess = if self.ema_buffer_error > 0.0 {
                self.ema_buffer_error - Self::BUFFER_DEADBAND_TICKS
            } else {
                self.ema_buffer_error + Self::BUFFER_DEADBAND_TICKS
            };
            let max_delta = self.config.clock_sync_max_scale_delta;
            let delta = (-excess * Self::PROPORTIONAL_GAIN).clamp(-max_delta, max_delta);
            self.time_scale = 1.0 + delta;
        }
    }

    pub fn desired_time_scale(&self) -> f64 {
        self.time_scale
    }

    pub fn interp_delay_ticks(&self) -> f64 {
        self.interp_delay_ticks
    }

    pub fn rtt_ms(&self) -> f64 {
        self.rtt_ms
    }

    pub fn jitter_ms(&self) -> f64 {
        self.jitter_ms
    }

    pub fn server_buffer_depth(&self) -> u8 {
        self.server_buffer_depth
    }

    pub fn target_buffer_ticks(&self) -> u32 {
        self.target_buffer_ticks
    }

    /// Advances the fractional client tick accumulator for one 64 Hz physics frame and returns
    /// how many deterministic `1/64 s` client simulation ticks to run (`0..=2`).
    pub fn advance_client_steps(&mut self) -> u32 {
        self.tick_accumulator += self.time_scale;
        let steps = ((self.tick_accumulator + 1e-9).floor().max(0.0) as u32).min(2);
        self.tick_accumulator = (self.tick_accumulator - f64::from(steps)).clamp(0.0, 1.99);
        steps
    }
}
