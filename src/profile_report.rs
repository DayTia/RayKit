//! Read-only importer for V-Ray's Chrome Trace JSON export.
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EVENTS: usize = 250_000;
const MAX_OPEN_PER_THREAD: usize = 4096;

#[derive(Debug)]
pub(crate) struct Event {
    pub name: String,
    pub category: String,
    pub pid: i64,
    pub tid: i64,
    /// Offset from the first timed event, in the report's trace unit.
    pub start: f64,
    pub duration: f64,
}
#[derive(Debug)]
pub(crate) struct Group {
    pub name: String,
    pub category: String,
    /// Inclusive sampled duration, not exclusive nor elapsed render time.
    pub duration: f64,
    pub count: usize,
}
#[derive(Debug)]
pub(crate) struct Report {
    pub name: String,
    pub product: String,
    pub unit: &'static str,
    pub span: f64,
    pub skipped: usize,
    pub events: Vec<Event>,
    pub groups: Vec<Group>,
    pub track_names: BTreeMap<(i64, i64), String>,
}

fn safe_text(v: &Value) -> Option<String> {
    let text = v.as_str()?.trim();
    (!text.is_empty()).then(|| {
        text.chars()
            .take(240)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect()
    })
}

fn product_label(v: &Value) -> Option<String> {
    let name = safe_text(v).or_else(|| safe_text(&v["name"]))?;
    let normalized = name.to_ascii_lowercase();
    if !normalized.contains("v-ray") && !normalized.contains("vray") {
        return None;
    }
    Some(match safe_text(&v["version"]) {
        Some(version) if !name.ends_with(&version) => format!("{name} · {version}"),
        _ => name,
    })
}

fn unit(v: &Value) -> Result<&'static str, String> {
    // In Chrome Trace, displayTimeUnit is presentation only. ts/dur remain µs.
    // Accept explicit input units if a trace declares them separately.
    match v.get("timeUnit").or_else(|| v.get("timestampUnit")) {
        None => Ok("µs"),
        Some(unit) => match unit.as_str() {
            Some("ns") => Ok("ns"),
            Some("us" | "µs" | "μs") => Ok("µs"),
            Some("ms") => Ok("ms"),
            Some("s") => Ok("s"),
            _ => Err("The trace declares an unsupported timestamp unit.".into()),
        },
    }
}

pub(crate) fn format_duration(value: f64, unit: &str) -> String {
    let seconds = match unit {
        "ns" => value * 1e-9,
        "µs" => value * 1e-6,
        "ms" => value * 1e-3,
        "s" => value,
        _ => return format!("{value:.2} {unit}"),
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return "—".into();
    }
    if seconds >= 3600.0 {
        let total = seconds.round() as u64;
        format!(
            "{} h {:02} m {:02} s",
            total / 3600,
            (total / 60) % 60,
            total % 60
        )
    } else if seconds >= 60.0 {
        let tenths = (seconds * 10.0).round() as u64;
        format!("{} m {:04.1} s", tenths / 600, (tenths % 600) as f64 / 10.0)
    } else if seconds >= 1.0 {
        format!("{seconds:.2} s")
    } else if seconds >= 1e-3 {
        format!("{:.2} ms", seconds * 1e3)
    } else if seconds >= 1e-6 {
        format!("{:.2} µs", seconds * 1e6)
    } else {
        format!("{:.0} ns", seconds * 1e9)
    }
}

fn json_source(path: &Path) -> Result<PathBuf, String> {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("json") {
        return Ok(path.to_path_buf());
    }
    if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm") {
        let json = path.with_extension("json");
        if fs::symlink_metadata(&json).is_ok_and(|m| m.is_file()) {
            return Ok(json);
        }
        return Err("This HTML needs its matching .json export in the same folder. Open the JSON from V-Ray Profiler's Output Directory.".into());
    }
    Err("Select a V-Ray Profiler JSON report or its HTML companion.".into())
}

pub(crate) fn load(path: &Path) -> Result<Report, String> {
    let source = json_source(path)?;
    let metadata = fs::symlink_metadata(&source)
        .map_err(|e| format!("Could not open the profiler report: {e}"))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_BYTES {
        return Err("The report must be a regular JSON file up to 32 MiB.".into());
    }
    let mut contents = Vec::new();
    File::open(&source)
        .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut contents))
        .map_err(|e| format!("Could not read the profiler report: {e}"))?;
    if contents.len() as u64 > MAX_BYTES {
        return Err("The profiler report exceeds 32 MiB.".into());
    }
    let file_name = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Profiler report");
    parse(file_name, &contents)
}

struct Begin {
    name: String,
    category: String,
    time: f64,
}

fn trace_id(value: &Value) -> Option<i64> {
    match value {
        Value::Null => Some(0),
        Value::String(s) => s.parse().ok(),
        _ => value.as_i64(),
    }
}
fn stamp(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|value| value.is_finite() && value.abs() <= 1e18)
}

fn parse(name: &str, input: &[u8]) -> Result<Report, String> {
    let input = input.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(input);
    let raw: Value = serde_json::from_slice(input).map_err(|e| {
        format!(
            "Invalid profiler JSON at line {}, column {}.",
            e.line(),
            e.column()
        )
    })?;
    let product = product_label(&raw["product"])
        .ok_or("This JSON does not identify a V-Ray profiler product.")?;
    let unit = unit(&raw)?;
    let records = raw["traceEvents"]
        .as_array()
        .ok_or("This V-Ray report does not contain a traceEvents array.")?;
    if records.len() > MAX_EVENTS {
        return Err("This trace contains over 250,000 records. Export a smaller report or use a lower profiler depth.".into());
    }

    let mut events = Vec::new();
    let mut begins: BTreeMap<(i64, i64), Vec<Option<Begin>>> = BTreeMap::new();
    let mut skipped = 0usize;
    let mut track_names = BTreeMap::new();
    for value in records {
        let phase = value["ph"].as_str().unwrap_or("");
        if phase == "M" && value["name"].as_str() == Some("thread_name") {
            if let (Some(pid), Some(tid), Some(label)) = (
                trace_id(&value["pid"]),
                trace_id(&value["tid"]),
                safe_text(&value["args"]["name"]),
            ) {
                track_names.insert((pid, tid), label);
            }
        }
        if matches!(phase, "M" | "i" | "I" | "C") {
            // Metadata and point events do not contribute to this duration view.
            continue;
        }
        let (Some(pid), Some(tid)) = (trace_id(&value["pid"]), trace_id(&value["tid"])) else {
            skipped += 1;
            continue;
        };
        let label = || {
            let name = safe_text(&value["name"])?;
            let category = safe_text(&value["cat"]).unwrap_or_else(|| "Uncategorized".into());
            Some((name, category))
        };
        match phase {
            "B" => {
                let begin = stamp(&value["ts"])
                    .zip(label())
                    .map(|(time, (name, category))| Begin {
                        time,
                        name,
                        category,
                    });
                let stack = begins.entry((pid, tid)).or_default();
                if stack.len() >= MAX_OPEN_PER_THREAD {
                    return Err("This trace exceeds the supported span nesting depth.".into());
                }
                stack.push(begin);
            }
            "E" => {
                let begin = begins.get_mut(&(pid, tid)).and_then(Vec::pop).flatten();
                match begin.zip(stamp(&value["ts"])) {
                    Some((b, end)) if end >= b.time => events.push(Event {
                        name: b.name,
                        category: b.category,
                        pid,
                        tid,
                        start: b.time,
                        duration: end - b.time,
                    }),
                    _ => skipped += 1,
                }
            }
            "X" | "" => match stamp(&value["ts"]).zip(stamp(&value["dur"])).zip(label()) {
                Some(((start, duration), (name, category))) if duration >= 0.0 => {
                    events.push(Event {
                        name,
                        category,
                        pid,
                        tid,
                        start,
                        duration,
                    })
                }
                _ => skipped += 1,
            },
            _ => skipped += 1,
        }
    }
    skipped += begins.values().map(Vec::len).sum::<usize>();
    if events.is_empty() {
        return Err("No supported timed operations were found in this trace.".into());
    }

    events.sort_by(|a, b| {
        a.start
            .total_cmp(&b.start)
            .then(b.duration.total_cmp(&a.duration))
    });
    let origin = events[0].start;
    let mut span = 0.0_f64;
    let mut groups = BTreeMap::<(String, String), (f64, usize)>::new();
    for event in &mut events {
        event.start -= origin;
        span = span.max(event.start + event.duration);
        let sums = groups
            .entry((event.category.clone(), event.name.clone()))
            .or_default();
        sums.0 += event.duration;
        sums.1 += 1;
    }
    let mut groups: Vec<_> = groups
        .into_iter()
        .map(|((category, name), (duration, count))| Group {
            name,
            category,
            duration,
            count,
        })
        .collect();
    groups.sort_by(|a, b| {
        b.duration
            .total_cmp(&a.duration)
            .then(a.category.cmp(&b.category))
            .then(a.name.cmp(&b.name))
    });
    Ok(Report {
        name: name.into(),
        product,
        unit,
        span,
        skipped,
        events,
        groups,
        track_names,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn report(events: &str) -> Report {
        parse("demo.json", format!(r#"{{"product":{{"name":"V-Ray 7 for Cinema 4D","version":"7.40"}},"displayTimeUnit":"ns","traceEvents":{events}}}"#).as_bytes()).unwrap()
    }
    #[test]
    fn overlapping_and_nested_work_is_not_elapsed_time() {
        let r = report(
            r#"[
            {"name":"Reflection","cat":"Shading","ph":"X","pid":1,"tid":2,"ts":1000000,"dur":1000000},
            {"name":"Reflection","cat":"Shading","ph":"X","pid":1,"tid":3,"ts":1400000,"dur":1000000},
            {"name":"Render","cat":"System","ph":"B","pid":1,"tid":2,"ts":900000},
            {"ph":"E","pid":1,"tid":2,"ts":2500000},
            {"ph":"M","name":"thread_name"}
        ]"#,
        );
        assert_eq!(r.unit, "µs");
        assert_eq!(r.span, 1_600_000.0);
        assert_eq!(r.groups[0].duration, 2_000_000.0);
        assert_eq!(r.groups[0].count, 2);
        assert_eq!(r.events[0].start, 0.0);
        assert_eq!(r.skipped, 0);
        assert_eq!(format_duration(r.span, r.unit), "1.60 s");
        assert_eq!(format_duration(72_900_000.0, "µs"), "1 m 12.9 s");
    }
    #[test]
    fn invalid_entries_are_skipped_without_false_durations() {
        let r = report(
            r#"[
            {"ph":"B","name":"Open","pid":"7","tid":"8","ts":3},
            {"ph":"E","pid":"7","tid":"9","ts":8},
            {"ph":"X","name":"Bad","ts":1,"dur":-3},
            {"ph":"X","name":"Good","ts":2,"dur":10},
            {"ph":"X","name":"missing timestamp","dur":10}
        ]"#,
        );
        assert_eq!(r.skipped, 4);
        assert_eq!(r.events.len(), 1);
        assert_eq!(r.groups[0].category, "Uncategorized");
    }
    #[test]
    fn invalid_and_empty_envelopes_fail() {
        for input in [
            r#"<html><script>bad()</script>"#,
            r#"{"traceEvents":[]}"#,
            r#"{"product":{"name":"V-Ray"},"traceEvents":[]}"#,
            r#"{"product":"Other","traceEvents":[{"ph":"X","name":"Fake","ts":1,"dur":2}]}"#,
        ] {
            assert!(parse("broken", input.as_bytes()).is_err());
        }
    }
    #[test]
    fn html_never_executes_and_uses_its_named_sidecar_only() {
        let root =
            std::env::temp_dir().join(format!("raykit-profile-report-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let html = root.join("sample.html");
        let json = root.join("sample.json");
        fs::write(
            &html,
            "<script>document.location='https://invalid.example';</script>",
        )
        .unwrap();
        assert!(load(&html).unwrap_err().contains("matching .json"));
        fs::write(&json,br#"{"product":{"name":"V-Ray"},"timeUnit":"ns","traceEvents":[{"ph":"X","name":"Geometry","ts":12,"dur":2500000}]}"#).unwrap();
        let r = load(&html).unwrap();
        assert_eq!(r.name, "sample.json");
        assert_eq!(format_duration(r.span, r.unit), "2.50 ms");
        fs::remove_file(html).unwrap();
        fs::remove_file(json).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
