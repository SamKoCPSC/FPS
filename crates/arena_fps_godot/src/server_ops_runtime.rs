use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{SystemTime, UNIX_EPOCH};

use arena_fps_core::{
    DEMO_FORMAT_VERSION, DemoEncoder, DemoEvent, DemoFrame, DemoHeader, KEYFRAME_INTERVAL_TICKS,
    MatchConfig, OpsLogEvent, PROTOCOL_VERSION, PlayerSnapshot, SimConfig, SnapshotHistory,
};
use godot::classes::ProjectSettings;
use godot::prelude::*;

/// Resolves Godot virtual paths (`user://`, `res://`) into absolute OS paths while preserving
/// plain filesystem paths verbatim.
pub fn resolve_godot_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.starts_with("user://") || trimmed.starts_with("res://") {
        let global = ProjectSettings::singleton().globalize_path(trimmed);
        PathBuf::from(global.to_string())
    } else {
        PathBuf::from(trimmed)
    }
}

/// Generates a timestamped `.afps` file path inside `demo_dir`.
pub fn generate_demo_path(demo_dir: &str) -> PathBuf {
    let dir = resolve_godot_path(demo_dir);
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    dir.join(format!("match_{secs}.afps"))
}

/// Crash-flushing JSONL operational log writer for dedicated & listen servers.
pub struct OpsLogWriter {
    path: PathBuf,
    writer: BufWriter<File>,
}

impl OpsLogWriter {
    pub fn open(raw_path: &str) -> Result<Self, String> {
        let path = resolve_godot_path(raw_path);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create ops log directory: {e}"))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("Could not open ops log '{}': {e}", path.display()))?;
        Ok(Self {
            path,
            writer: BufWriter::new(file),
        })
    }

    pub fn record(&mut self, uptime_ms: u64, tick: u32, event: &OpsLogEvent) {
        let line = event.to_jsonl(uptime_ms, tick);
        if let Err(e) = writeln!(self.writer, "{line}").and_then(|()| self.writer.flush()) {
            godot_warn!("[OpsLog] Failed to write '{}': {e}", self.path.display());
        }
    }
}

/// Non-blocking dedicated-server stdin line reader running on a detached daemon thread.
pub struct StdinCommandPoller {
    rx: Receiver<String>,
}

impl StdinCommandPoller {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("arena-fps-stdin".to_string())
            .spawn(move || {
                let stdin = std::io::stdin();
                for line in stdin.lock().lines() {
                    match line {
                        Ok(text) => {
                            if tx.send(text).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
        Self { rx }
    }

    pub fn drain_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(line) = self.rx.try_recv() {
            out.push(line);
        }
        out
    }
}

/// Streaming `.afps` binary demo recorder writing keyframes every `KEYFRAME_INTERVAL_TICKS`
/// and compact quantized delta snapshots + events in between.
pub struct DemoFileRecorder {
    path: PathBuf,
    writer: BufWriter<File>,
    history: SnapshotHistory,
    last_snapshot_tick: u32,
    ticks_since_keyframe: u32,
    frame_count: usize,
    bytes_written: usize,
}

impl DemoFileRecorder {
    pub fn start(
        path: PathBuf,
        server_name: String,
        match_config: MatchConfig,
    ) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create demo directory: {e}"))?;
        }
        let file = File::create(&path)
            .map_err(|e| format!("Could not create demo '{}': {e}", path.display()))?;
        let mut writer = BufWriter::new(file);
        let header = DemoHeader {
            format_version: DEMO_FORMAT_VERSION,
            protocol_version: PROTOCOL_VERSION,
            tick_rate: SimConfig::DEFAULT.tick_rate as u16,
            server_name,
            match_config,
        };
        let header_bytes = DemoEncoder::encode_header(&header);
        writer
            .write_all(&header_bytes)
            .and_then(|()| writer.flush())
            .map_err(|e| format!("Could not write demo header: {e}"))?;
        Ok(Self {
            path,
            writer,
            history: SnapshotHistory::new(SnapshotHistory::DEFAULT_CAPACITY),
            last_snapshot_tick: 0,
            ticks_since_keyframe: KEYFRAME_INTERVAL_TICKS,
            frame_count: 0,
            bytes_written: header_bytes.len(),
        })
    }

    pub fn path_display(&self) -> String {
        self.path.display().to_string()
    }

    pub fn frame_count(&self) -> usize {
        self.frame_count
    }

    pub fn bytes_written(&self) -> usize {
        self.bytes_written
    }

    pub fn record_event(&mut self, tick: u32, event: DemoEvent) {
        let frame = DemoFrame { tick, event };
        let encoded = DemoEncoder::encode_frame(&frame);
        if let Err(e) = self.writer.write_all(&encoded) {
            godot_warn!("[Demo] Write failed on '{}': {e}", self.path.display());
            return;
        }
        self.frame_count += 1;
        self.bytes_written += encoded.len();
    }

    /// Records a world snapshot, automatically emitting a self-contained keyframe + roster
    /// every `KEYFRAME_INTERVAL_TICKS` ticks for fast timeline seeking.
    pub fn record_world_snapshot(
        &mut self,
        tick: u32,
        players: &[PlayerSnapshot],
        roster: &[(i64, String)],
    ) {
        if tick == 0 || tick <= self.last_snapshot_tick {
            return;
        }
        self.history.record_server_snapshot(tick, players);
        let emit_keyframe =
            self.last_snapshot_tick == 0 || self.ticks_since_keyframe >= KEYFRAME_INTERVAL_TICKS;
        if emit_keyframe {
            self.record_event(tick, DemoEvent::Roster(roster.to_vec()));
            let payload = self.history.encode_for_peer(tick, 0);
            self.record_event(tick, DemoEvent::KeyframeSnapshot(payload));
            self.ticks_since_keyframe = 1;
            let _ = self.writer.flush();
        } else {
            let payload = self.history.encode_for_peer(tick, self.last_snapshot_tick);
            self.record_event(tick, DemoEvent::DeltaSnapshot(payload));
            self.ticks_since_keyframe += 1;
        }
        self.last_snapshot_tick = tick;
    }

    pub fn finish(mut self) -> (String, usize, usize) {
        let _ = self.writer.flush();
        (
            self.path.display().to_string(),
            self.frame_count,
            self.bytes_written,
        )
    }
}
