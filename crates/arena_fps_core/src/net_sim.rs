use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Configuration for the deterministic in-app network condition simulator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetSimConfig {
    pub rtt_ms: f64,
    pub jitter_ms: f64,
    pub loss_rate: f32,
    pub seed: u64,
}

impl NetSimConfig {
    pub const DISABLED: Self = Self {
        rtt_ms: 0.0,
        jitter_ms: 0.0,
        loss_rate: 0.0,
        seed: 1,
    };

    pub const PRESET_GOOD: Self = Self {
        rtt_ms: 40.0,
        jitter_ms: 5.0,
        loss_rate: 0.0,
        seed: 101,
    };

    pub const PRESET_AVG: Self = Self {
        rtt_ms: 80.0,
        jitter_ms: 15.0,
        loss_rate: 0.02,
        seed: 202,
    };

    pub const PRESET_HARSH: Self = Self {
        rtt_ms: 120.0,
        jitter_ms: 25.0,
        loss_rate: 0.05,
        seed: 303,
    };

    pub fn sanitized(rtt_ms: f64, jitter_ms: f64, loss_rate: f32, seed: u64) -> Self {
        Self {
            rtt_ms: if rtt_ms.is_finite() {
                rtt_ms.clamp(0.0, 500.0)
            } else {
                0.0
            },
            jitter_ms: if jitter_ms.is_finite() {
                jitter_ms.clamp(0.0, 250.0)
            } else {
                0.0
            },
            loss_rate: if loss_rate.is_finite() {
                loss_rate.clamp(0.0, 0.5)
            } else {
                0.0
            },
            seed: if seed == 0 { 1 } else { seed },
        }
    }

    pub fn with_seed(self, seed: u64) -> Self {
        Self {
            seed: if seed == 0 { 1 } else { seed },
            ..self
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.rtt_ms <= 0.0 && self.jitter_ms <= 0.0 && self.loss_rate <= 0.0
    }

    pub fn one_way_delay_ms(&self) -> f64 {
        self.rtt_ms * 0.5
    }

    pub fn summary(&self) -> String {
        if self.is_disabled() {
            "OFF".to_string()
        } else {
            format!(
                "{:.0}ms ±{:.0}ms {:.0}%",
                self.rtt_ms,
                self.jitter_ms,
                self.loss_rate * 100.0
            )
        }
    }

    /// Parses `--net-lag-ms=`, `--net-jitter-ms=`, `--net-loss=`, and `--net-seed=` CLI flags,
    /// returning the sanitized config plus any human-readable warning strings for invalid values.
    pub fn from_cli_args<I, S>(args: I) -> (Self, Vec<String>)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut cfg = Self::DISABLED;
        let mut warnings = Vec::new();

        for raw in args {
            let arg = raw.as_ref();
            if let Some(val) = arg.strip_prefix("--net-lag-ms=") {
                match val.parse::<f64>() {
                    Ok(v) if v.is_finite() && (0.0..=500.0).contains(&v) => cfg.rtt_ms = v,
                    _ => warnings.push(format!(
                        "[Net] Invalid --net-lag-ms argument '{arg}'; expected 0..=500."
                    )),
                }
            } else if let Some(val) = arg.strip_prefix("--net-jitter-ms=") {
                match val.parse::<f64>() {
                    Ok(v) if v.is_finite() && (0.0..=250.0).contains(&v) => cfg.jitter_ms = v,
                    _ => warnings.push(format!(
                        "[Net] Invalid --net-jitter-ms argument '{arg}'; expected 0..=250."
                    )),
                }
            } else if let Some(val) = arg.strip_prefix("--net-loss=") {
                match val.parse::<f32>() {
                    Ok(v) if v.is_finite() && (0.0..=0.5).contains(&v) => cfg.loss_rate = v,
                    _ => warnings.push(format!(
                        "[Net] Invalid --net-loss argument '{arg}'; expected 0.0..=0.5."
                    )),
                }
            } else if let Some(val) = arg.strip_prefix("--net-seed=") {
                match val.parse::<u64>() {
                    Ok(v) if v > 0 => cfg.seed = v,
                    _ => warnings.push(format!(
                        "[Net] Invalid --net-seed argument '{arg}'; expected integer >= 1."
                    )),
                }
            }
        }

        (cfg, warnings)
    }
}

impl Default for NetSimConfig {
    fn default() -> Self {
        Self::DISABLED
    }
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 { 1 } else { seed })
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[0.0, 1.0)`.
    fn next_unit_f64(&mut self) -> f64 {
        // Use top 53 bits for full f64 mantissa precision.
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

struct ScheduledPacket<T> {
    deliver_at_ms: u64,
    seq: u64,
    payload: T,
}

impl<T> PartialEq for ScheduledPacket<T> {
    fn eq(&self, other: &Self) -> bool {
        self.deliver_at_ms == other.deliver_at_ms && self.seq == other.seq
    }
}

impl<T> Eq for ScheduledPacket<T> {}

impl<T> PartialOrd for ScheduledPacket<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for ScheduledPacket<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse ordering so BinaryHeap acts as a min-heap by (deliver_at_ms, seq).
        other
            .deliver_at_ms
            .cmp(&self.deliver_at_ms)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

/// Deterministic delay/jitter/loss packet queue for testing real-internet netcode conditions.
pub struct PacketDelayQueue<T> {
    config: NetSimConfig,
    rng: SplitMix64,
    pending: BinaryHeap<ScheduledPacket<T>>,
    next_seq: u64,
    dropped_count: u64,
}

impl<T> PacketDelayQueue<T> {
    pub fn new(config: NetSimConfig) -> Self {
        Self {
            rng: SplitMix64::new(config.seed),
            config,
            pending: BinaryHeap::new(),
            next_seq: 0,
            dropped_count: 0,
        }
    }

    pub fn config(&self) -> NetSimConfig {
        self.config
    }

    pub fn set_config(&mut self, config: NetSimConfig) {
        self.config = config;
        self.rng = SplitMix64::new(config.seed);
    }

    pub fn enqueue(&mut self, now_ms: u64, payload: T) {
        if self.config.is_disabled() {
            let seq = self.next_seq;
            self.next_seq = self.next_seq.wrapping_add(1);
            self.pending.push(ScheduledPacket {
                deliver_at_ms: now_ms,
                seq,
                payload,
            });
            return;
        }

        if self.config.loss_rate > 0.0 && self.rng.next_unit_f64() < f64::from(self.config.loss_rate)
        {
            self.dropped_count = self.dropped_count.saturating_add(1);
            return;
        }

        let jitter_offset = if self.config.jitter_ms > 0.0 {
            (self.rng.next_unit_f64() * 2.0 - 1.0) * self.config.jitter_ms
        } else {
            0.0
        };
        let delay_ms = (self.config.one_way_delay_ms() + jitter_offset)
            .max(0.0)
            .round() as u64;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.pending.push(ScheduledPacket {
            deliver_at_ms: now_ms.saturating_add(delay_ms),
            seq,
            payload,
        });
    }

    pub fn drain_ready(&mut self, now_ms: u64) -> Vec<T> {
        let mut ready = Vec::new();
        while self
            .pending
            .peek()
            .is_some_and(|pkt| pkt.deliver_at_ms <= now_ms)
        {
            if let Some(pkt) = self.pending.pop() {
                ready.push(pkt.payload);
            }
        }
        ready
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped_count
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}
