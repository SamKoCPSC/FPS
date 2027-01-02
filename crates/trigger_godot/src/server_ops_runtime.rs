use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{SystemTime, UNIX_EPOCH};

use trigger_core::{
    DEMO_FORMAT_VERSION, DemoEncoder, DemoEvent, DemoFrame, DemoHeader, DemoRecording, DemoSummary,
    KEYFRAME_INTERVAL_TICKS, MAX_DEMO_FILE_BYTES, MapRegistry, MatchConfig, OpsLogEvent,
    PROTOCOL_VERSION, PlayerSnapshot, SnapshotHistory,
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

/// Generates a collision-free millisecond-timestamped `.afps` file path inside `demo_dir`.
pub fn generate_demo_path(demo_dir: &str) -> PathBuf {
    let dir = resolve_godot_path(demo_dir);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let candidate = dir.join(format!("match_{millis}.afps"));
    if !candidate.exists() {
        return candidate;
    }
    let mut suffix = 1u32;
    loop {
        let next = dir.join(format!("match_{millis}_{suffix}.afps"));
        if !next.exists() {
            return next;
        }
        suffix = suffix.saturating_add(1);
    }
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
        if let Err(e) = std::thread::Builder::new()
            .name("trigger-stdin".to_string())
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
            })
        {
            godot_warn!("[Admin] Could not spawn stdin reader thread: {e}");
        }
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
    last_frame_tick: u32,
    last_snapshot_tick: u32,
    ticks_since_keyframe: u32,
    frame_count: usize,
    bytes_written: usize,
}

impl DemoFileRecorder {
    pub fn start(
        path: PathBuf,
        server_name: String,
        map_id: String,
        match_config: MatchConfig,
        tick_rate: u16,
        maps: &MapRegistry,
        content_hash: u64,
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
            tick_rate,
            server_name,
            map_id: maps.sanitize_id(&map_id).to_string(),
            match_config,
            content_hash,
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
            last_frame_tick: 0,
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
        let clamped_tick = tick.max(self.last_frame_tick).max(1);
        let frame = DemoFrame {
            tick: clamped_tick,
            event,
        };
        let encoded = DemoEncoder::encode_frame(&frame);
        if let Err(e) = self.writer.write_all(&encoded) {
            godot_warn!("[Demo] Write failed on '{}': {e}", self.path.display());
            return;
        }
        self.last_frame_tick = clamped_tick;
        self.frame_count += 1;
        self.bytes_written += encoded.len();
    }

    /// Records a world snapshot, automatically emitting a self-contained keyframe + roster
    /// every `KEYFRAME_INTERVAL_TICKS` ticks for fast timeline seeking.
    pub fn record_world_snapshot(
        &mut self,
        tick: u32,
        players: &[PlayerSnapshot],
        make_roster: impl FnOnce() -> Vec<(i64, String)>,
    ) {
        if tick == 0 || tick <= self.last_snapshot_tick || tick < self.last_frame_tick {
            return;
        }
        self.history.record_server_snapshot(tick, players);
        let emit_keyframe =
            self.last_snapshot_tick == 0 || self.ticks_since_keyframe >= KEYFRAME_INTERVAL_TICKS;
        if emit_keyframe {
            self.record_event(tick, DemoEvent::Roster(make_roster()));
            let payload = self.history.encode_for_peer(tick, 0);
            self.record_event(tick, DemoEvent::KeyframeSnapshot(payload));
            self.ticks_since_keyframe = 1;
            if let Err(e) = self.writer.flush() {
                godot_warn!("[Demo] Keyframe flush failed on '{}': {e}", self.path.display());
            }
        } else {
            let payload = self.history.encode_for_peer(tick, self.last_snapshot_tick);
            self.record_event(tick, DemoEvent::DeltaSnapshot(payload));
            self.ticks_since_keyframe += 1;
        }
        self.last_snapshot_tick = tick;
    }

    pub fn finish(mut self) -> Result<(String, usize, usize), String> {
        let path_str = self.path.display().to_string();
        if let Err(e) = self.writer.flush() {
            godot_warn!("[Demo] Final flush failed on '{path_str}': {e}");
            return Err(format!("Failed to flush demo '{path_str}': {e}"));
        }
        Ok((path_str, self.frame_count, self.bytes_written))
    }
}

/// Metadata entry displayed by the Replays browser screen.
#[derive(Debug, Clone)]
pub struct DemoFileEntry {
    pub path: PathBuf,
    pub file_name: String,
    pub file_size_bytes: u64,
    pub summary: Result<DemoSummary, String>,
}

/// Scans `demo_dir` for `*.afps` demo files, sorted newest-first.
pub fn list_demo_files(demo_dir: &str) -> Vec<DemoFileEntry> {
    let dir = resolve_godot_path(demo_dir);
    let Ok(read_dir) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_afps = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("afps"));
        if !is_afps {
            continue;
        }
        let meta = entry.metadata().ok();
        let modified = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .unwrap_or(UNIX_EPOCH);
        let file_size_bytes = meta.as_ref().map_or(0, fs::Metadata::len);
        let file_name = path
            .file_name()
            .map_or_else(|| "demo.afps".to_string(), |n| n.to_string_lossy().into_owned());
        let summary = inspect_demo_file(&path);
        entries.push((
            modified,
            DemoFileEntry {
                path,
                file_name,
                file_size_bytes,
                summary,
            },
        ));
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.file_name.cmp(&b.1.file_name)));
    entries.into_iter().map(|(_, item)| item).collect()
}

fn read_demo_bytes_bounded(path: &Path) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("Could not open '{}': {e}", path.display()))?;
    let max_bytes = MAX_DEMO_FILE_BYTES as u64;
    if let Ok(meta) = file.metadata()
        && meta.len() > max_bytes
    {
        return Err(format!(
            "Demo '{}' exceeds maximum size ({} bytes > {} bytes)",
            path.display(),
            meta.len(),
            MAX_DEMO_FILE_BYTES
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read '{}': {e}", path.display()))?;
    if bytes.len() > MAX_DEMO_FILE_BYTES {
        return Err(format!(
            "Demo '{}' exceeds maximum size (> {} bytes)",
            path.display(),
            MAX_DEMO_FILE_BYTES
        ));
    }
    Ok(bytes)
}

pub fn inspect_demo_file(path: &Path) -> Result<DemoSummary, String> {
    let bytes = read_demo_bytes_bounded(path)?;
    DemoRecording::inspect_summary(&bytes).map_err(|e| format!("Invalid demo: {e:?}"))
}

pub fn load_demo_file(
    raw_path: &str,
    expected_content_hash: u64,
) -> Result<DemoRecording, String> {
    let path = resolve_godot_path(raw_path);
    let bytes = read_demo_bytes_bounded(&path)?;
    DemoRecording::decode_bytes_with_content_hash(&bytes, expected_content_hash).map_err(|e| {
        match e {
            trigger_core::DemoError::ContentConfigMismatch { expected, actual } => format!(
                "Demo '{}' uses a different content config (recorded 0x{actual:016x} vs local 0x{expected:016x}).",
                path.display()
            ),
            other => format!("Could not parse demo '{}': {other:?}", path.display()),
        }
    })
}
