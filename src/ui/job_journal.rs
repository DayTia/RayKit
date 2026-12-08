//! Local, bounded job history and adapters for utility-owned workers.
use super::*;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const LOG_LIMIT: usize = 700;
const HISTORY_BYTES: u64 = 48 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Sequence,
    TextureBatch,
    Gi,
    Lens,
    Glare,
}

impl Kind {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Sequence => "Denoise sequence",
            Self::TextureBatch => "Texture batch",
            Self::Gi => "GI Maps",
            Self::Lens => "Lens map export",
            Self::Glare => "Glare HDR export",
        }
    }
    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Sequence => "denoise",
            Self::TextureBatch => "tiled",
            Self::Gi => "gi",
            Self::Lens => "lens",
            Self::Glare => "glare",
        }
    }
    fn tool(self) -> Tool {
        match self {
            Self::Sequence => Tool::Denoise,
            Self::TextureBatch => Tool::Tiled,
            _ => Tool::Mesh,
        }
    }
    fn index(self) -> u64 {
        self as u64
    }
    fn parse(value: u64) -> Option<Self> {
        [
            Self::Sequence,
            Self::TextureBatch,
            Self::Gi,
            Self::Lens,
            Self::Glare,
        ]
        .get(value as usize)
        .copied()
    }
}

#[derive(Clone)]
pub(super) struct RenderDraft {
    pub input: PathBuf,
    pub output: PathBuf,
    pub frame: u32,
    pub queue: RenderQueueForm,
    pub options: RenderOptions,
    pub includes: core::RenderIncludes,
    pub profiler: core::RenderProfiler,
    pub detailed: bool,
    pub vfb: bool,
}

#[derive(Default)]
pub(super) struct Extra {
    pub start: u64,
    pub kind: Option<Kind>,
    pub settings: String,
    pub items: Vec<(String, String)>,
    pub draft: Option<RenderDraft>,
}

pub(super) struct Observation {
    pub kind: Kind,
    pub marker: Instant,
    pub input: PathBuf,
    pub output: PathBuf,
    pub state: State,
    pub reason: Option<String>,
    pub logs: VecDeque<String>,
    pub items: Vec<(String, String)>,
}

impl Record {
    pub(super) fn active(&self) -> bool {
        self.job.is_some()
            || self.extra.kind.is_some() && matches!(self.state, State::Running | State::Stopping)
    }
    pub(super) fn title(&self) -> &'static str {
        self.extra.kind.map_or(meta(self.t).title, Kind::title)
    }
    pub(super) fn icon_key(&self) -> &'static str {
        self.extra.kind.map_or(meta(self.t).key, Kind::icon)
    }
}

#[derive(Default)]
pub(super) struct Journal {
    path: Option<PathBuf>,
    seen: HashMap<Kind, (Instant, u64)>,
    dirty: bool,
    unreadable: bool,
    flush_at: Option<Instant>,
    pub error: Option<String>,
}

pub(super) fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn started_label(time: u64) -> String {
    if time == 0 {
        return "Start time unavailable".into();
    }
    // Date is expressed in UTC and includes the day, so two runs of the same shot
    // remain distinguishable even across a restart or a time zone change.
    let days = (time / 86400).min(i32::MAX as u64) as i64 + 719468;
    let era = days.div_euclid(146097);
    let doe = days.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} · {:02}:{:02}:{:02} UTC",
        time / 3600 % 24,
        time / 60 % 60,
        time % 60
    )
}

pub(super) fn frame_items(r: &Record) -> Vec<(String, String)> {
    use crate::core::frame_queue::FrameState::*;
    if let Some(report) = r
        .frame_queue
        .as_ref()
        .and_then(|report| report.try_lock().ok())
    {
        report
            .iter()
            .map(|row| {
                let status = match &row.state {
                    Pending => "Pending".into(),
                    Inspecting => "Checking existing".into(),
                    Rendering => "Rendering".into(),
                    Rendered => "Saved".into(),
                    Skipped => "Skipped · already exists".into(),
                    Cancelled => "Cancelled".into(),
                    Failed(why) => format!("Failed: {why}"),
                };
                (format!("Frame {}", row.frame), status)
            })
            .collect()
    } else {
        r.extra.items.clone()
    }
}

impl Journal {
    pub(super) fn load(path: Option<PathBuf>) -> (Self, Vec<Record>) {
        let mut journal = Self {
            path,
            ..Default::default()
        };
        let mut rows = Vec::new();
        if let Some(path) = &journal.path {
            match read(path) {
                Ok(loaded) => rows = loaded,
                Err(error) => {
                    journal.error = Some(error);
                    journal.unreadable = true;
                }
            }
        }
        (journal, rows)
    }

    pub(super) fn dirty(&mut self) {
        self.dirty = true;
        self.flush_at
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
    }

    pub(super) fn wait_to_flush(&self) -> Option<Duration> {
        self.flush_at
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    pub(super) fn flush(&mut self, rows: &[Record], force: bool) {
        if !self.dirty || (!force && self.flush_at.is_some_and(|at| at > Instant::now())) {
            return;
        }
        self.dirty = false;
        self.flush_at = None;
        if let Some(path) = &self.path {
            if !self.unreadable || !path.exists() {
                self.error = write(path, rows)
                    .err()
                    .map(|e| format!("Job history could not be saved: {e}"));
            }
        }
    }

    pub(super) fn sync(
        &mut self,
        events: impl IntoIterator<Item = Observation>,
        rows: &mut Vec<Record>,
        serial: &mut u64,
        selected: Option<u64>,
    ) {
        for event in events {
            let previous = self.seen.get(&event.kind).copied();
            let id = if let Some((_, id)) = previous.filter(|(at, _)| *at == event.marker) {
                id
            } else {
                *serial = serial.saturating_add(1);
                let id = *serial;
                self.seen.insert(event.kind, (event.marker, id));
                rows.insert(
                    0,
                    Record {
                        id,
                        t: event.kind.tool(),
                        input: event.input.clone(),
                        output: event.output.clone(),
                        at: event.marker,
                        elapsed: None,
                        state: event.state,
                        logs: VecDeque::new(),
                        job: None,
                        reason: None,
                        vfb_requested: false,
                        frame_queue: None,
                        timing: None,
                        extra: Extra {
                            start: timestamp(),
                            kind: Some(event.kind),
                            ..Default::default()
                        },
                    },
                );
                self.dirty();
                id
            };
            if let Some(r) = rows.iter_mut().find(|r| r.id == id && r.elapsed.is_none()) {
                if r.state != event.state
                    || r.logs != event.logs
                    || r.reason != event.reason
                    || r.extra.items != event.items
                {
                    self.dirty();
                }
                r.state = event.state;
                r.logs = event.logs;
                r.reason = event.reason;
                r.extra.items = event.items;
                r.input = event.input;
                r.output = event.output;
                if !r.active() && r.elapsed.is_none() {
                    r.elapsed = Some(r.at.elapsed());
                }
            }
        }
        while rows.len() > MAX_HISTORY {
            let Some(i) = rows
                .iter()
                .rposition(|r| !r.active() && Some(r.id) != selected)
            else {
                break;
            };
            rows.remove(i);
            self.dirty();
        }
    }
}

fn read(path: &Path) -> Result<Vec<Record>, String> {
    match fs::metadata(path) {
        Ok(meta) if meta.len() <= HISTORY_BYTES => {}
        Ok(_) => {
            return Err(
                "Job history exceeds its size limit. The original was left untouched.".into(),
            );
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("Cannot read job history: {err}")),
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Job history is unreadable. The original was left untouched.")?;
    if json["version"] != 1 {
        return Err("Unknown job history format. The original was left untouched.".into());
    }
    let entries = json["jobs"]
        .as_array()
        .ok_or("Job history is missing its entries.")?;
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for entry in entries.iter().take(MAX_HISTORY) {
        let Some(id) = entry["id"]
            .as_u64()
            .filter(|n| *n > 0 && *n < u64::MAX - 1024)
        else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let Some(&tool) = entry["tool"].as_u64().and_then(|n| TOOLS.get(n as usize)) else {
            continue;
        };
        let str_value = |key: &str| entry[key].as_str().unwrap_or_default();
        let (state, interrupted) = match str_value("state") {
            "Complete" => (State::Done, false),
            "Failed" => (State::Failed, false),
            "Cancelled" => (State::Cancelled, false),
            _ => (State::Failed, true),
        };
        let logs = entry["logs"]
            .as_array()
            .into_iter()
            .flatten()
            .take(LOG_LIMIT)
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let items = entry["items"]
            .as_array()
            .into_iter()
            .flatten()
            .take(1200)
            .filter_map(|r| {
                Some((
                    r.get(0)?.as_str()?.to_owned(),
                    r.get(1)?.as_str()?.to_owned(),
                ))
            })
            .collect();
        rows.push(Record {
            id,
            t: tool,
            input: str_value("input").into(),
            output: str_value("output").into(),
            at: Instant::now(),
            elapsed: Some(Duration::from_millis(
                entry["elapsed_ms"].as_u64().unwrap_or(0),
            )),
            state,
            logs,
            job: None,
            reason: if interrupted {
                Some("RayKit closed before this job reported an outcome.".into())
            } else {
                entry["reason"].as_str().map(str::to_owned)
            },
            timing: None,
            vfb_requested: false,
            frame_queue: None,
            extra: Extra {
                start: entry["start"].as_u64().unwrap_or(0),
                kind: entry["kind"].as_u64().and_then(Kind::parse),
                settings: str_value("settings").to_owned(),
                items,
                draft: None,
            },
        });
    }
    Ok(rows)
}

fn write(path: &Path, rows: &[Record]) -> std::io::Result<()> {
    let entries: Vec<_> = rows.iter().take(MAX_HISTORY).map(|r| json!({
        "id":r.id, "tool":idx(r.t), "kind":r.extra.kind.map(Kind::index), "start":r.extra.start,
        "state":r.state.caption(), "elapsed_ms":r.elapsed.unwrap_or_else(|| r.at.elapsed()).as_millis() as u64,
        "input":r.input.to_string_lossy(), "output":r.output.to_string_lossy(),
        "reason":r.reason, "logs":r.logs, "items":frame_items(r), "settings":r.extra.settings,
    })).collect();
    let bytes =
        serde_json::to_vec(&json!({"version":1,"jobs":entries})).map_err(std::io::Error::other)?;
    if bytes.len() as u64 > HISTORY_BYTES {
        return Err(std::io::Error::other("History size limit reached"));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(tmp);
        return Err(err);
    }
    Ok(())
}

impl App {
    pub(super) fn sync_job_observations(&mut self) {
        let form = &self.denoise_sequence;
        let sequence = self.sequence_marker.and_then(|marker| {
            let (caption, failed) = form.status.as_ref()?;
            let state = if self.sequence_job.is_some() {
                if caption.starts_with("Stopping") {
                    State::Stopping
                } else {
                    State::Running
                }
            } else if *failed {
                if caption.to_ascii_lowercase().contains("cancel") {
                    State::Cancelled
                } else {
                    State::Failed
                }
            } else {
                State::Done
            };
            let items = form
                .progress
                .map(|(done, total)| vec![("Frames".into(), format!("{done} / {total}"))])
                .unwrap_or_default();
            Some(Observation {
                kind: Kind::Sequence,
                marker,
                input: PathBuf::from(form.input.trim()),
                output: PathBuf::from(form.destination.trim()),
                state,
                reason: (*failed).then(|| caption.clone()),
                logs: form.log.clone(),
                items,
            })
        });
        let observed = [
            sequence,
            self.texture_batch.job_observation(),
            self.gi_maps.job_observation(),
            self.lens_maps.job_observation(),
            self.glare_kernel.job_observation(),
        ];
        self.job_journal.sync(
            observed.into_iter().flatten(),
            &mut self.jobs,
            &mut self.serial,
            self.opened_job,
        );
    }

    pub(super) fn stop_job_observation(&mut self, kind: Kind) {
        match kind {
            Kind::Sequence => {
                if let Some(job) = &self.sequence_job {
                    job.cancel();
                    self.denoise_sequence.status = Some(("Stopping sequence…".into(), false));
                }
            }
            Kind::TextureBatch => self.texture_batch.cancel(),
            Kind::Gi => self.gi_maps.cancel(),
            Kind::Lens => self.lens_maps.cancel(),
            Kind::Glare => self.glare_kernel.cancel(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_completed_and_interrupted_records_without_resuming_workers() {
        let dir =
            std::env::temp_dir().join(format!("raykit-job-journal-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _temp = Temp(dir.clone());
        let path = dir.join("history.json");
        let (mut journal, mut rows) = Journal::load(Some(path.clone()));
        let mut serial = 0;
        let marker = Instant::now();
        let observe = |kind, state| Observation {
            kind,
            marker,
            input: "shot.0001.exr".into(),
            output: "out".into(),
            state,
            reason: None,
            logs: ["test log".into()].into(),
            items: vec![("Frame 1".into(), "Saved".into())],
        };
        journal.sync(
            [
                observe(Kind::Lens, State::Done),
                observe(Kind::Sequence, State::Running),
            ],
            &mut rows,
            &mut serial,
            None,
        );
        assert_eq!(rows.len(), 2);
        assert!(rows[0].active());
        journal.flush(&rows, true);
        let (_, restored) = Journal::load(Some(path.clone()));
        assert_eq!(restored.len(), 2);
        assert!(restored.iter().all(|r| !r.active()));
        assert!(
            restored[0].state == State::Failed
                && restored[0].reason.as_deref().unwrap().contains("before")
        );
        assert!(restored[1].state == State::Done && restored[1].extra.items.len() == 1);
        assert_eq!(restored[1].logs.front().unwrap(), "test log");
        fs::write(&path, b"broken").unwrap();
        let (mut journal, _) = Journal::load(Some(path.clone()));
        journal.dirty();
        journal.flush(&[], true);
        assert_eq!(fs::read(&path).unwrap(), b"broken");
    }
}
