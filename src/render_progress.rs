//! Small, version-tolerant parser for actual V-Ray Standalone progress messages.
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Preparing,
    Rendering,
    Saving,
}
impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing frame",
            Self::Rendering => "Rendering frame",
            Self::Saving => "Checking and saving output",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderProgress {
    pub frame: u32,
    pub phase: Phase,
    pub percent: Option<f32>,
    pub elapsed: Option<Duration>,
    pub eta: Option<Duration>,
}

impl RenderProgress {
    pub fn preparing(frame: u32) -> Self {
        Self {
            frame,
            phase: Phase::Preparing,
            percent: None,
            elapsed: None,
            eta: None,
        }
    }

    pub fn read_line(&mut self, line: &str) {
        let Some(body) = vendor_line(line) else {
            return;
        };
        if let Some(frame) = body
            .strip_prefix("Starting frame ")
            .and_then(|t| t.strip_suffix('.'))
            .and_then(|t| t.parse::<u32>().ok())
        {
            if frame == self.frame && self.phase == Phase::Preparing {
                self.phase = Phase::Rendering;
            }
            return;
        }
        let payload = if let Some(data) = body.strip_prefix("Rendering image...:") {
            data
        } else if let Some(data) = body.strip_prefix("Rendering image (pass ") {
            let Some((pass, data)) = data.split_once("):") else {
                return;
            };
            if pass.parse::<u64>().is_err() {
                return;
            }
            data
        } else {
            return;
        }
        .trim_start();
        if self.phase == Phase::Saving {
            return;
        }
        let Some((head, times)) = payload.split_once('[') else {
            return;
        };
        let head = head.trim_end();
        let Some((elapsed, rest)) = times.split_once(']') else {
            return;
        };
        let spent = parse_duration(elapsed, false);
        if head == "done" {
            self.saving();
            self.elapsed = spent.or(self.elapsed);
            return;
        }
        let Some(percent) = head
            .strip_suffix('%')
            .and_then(|raw| raw.parse::<f32>().ok())
            .filter(|p| p.is_finite() && (0.0..=100.0).contains(p))
        else {
            return;
        };
        self.phase = Phase::Rendering;
        // A 100% vendor update is not a committed output.
        self.percent = Some(percent.min(99.9));
        self.elapsed = spent;
        self.eta = rest
            .trim_start()
            .strip_prefix('[')
            .and_then(|t| t.split_once(']'))
            .and_then(|(t, _)| parse_duration(t, true))
            .filter(|d| !d.is_zero());
    }

    pub fn saving(&mut self) {
        self.phase = Phase::Saving;
        self.eta = None;
        self.percent = None;
    }
}

pub(crate) fn vendor_line(line: &str) -> Option<&str> {
    if line.len() > 1024 {
        return None;
    }
    let (timestamp, rest) = line.trim_start().strip_prefix('[')?.split_once(']')?;
    if timestamp.len() < 18
        || !timestamp.contains('|')
        || !timestamp.as_bytes().first()?.is_ascii_digit()
    {
        return None;
    }
    let (mem, rest) = rest.trim_start().strip_prefix('[')?.split_once(']')?;
    if mem.strip_suffix(" MB")?.parse::<u64>().is_err() {
        return None;
    }
    Some(rest.trim_start())
}

fn parse_duration(input: &str, estimate: bool) -> Option<Duration> {
    let mut chunks = input.split_ascii_whitespace();
    let h = chunks.next()?.strip_suffix('h')?.parse::<u32>().ok()?;
    let m = chunks.next()?.strip_suffix('m')?.parse::<u32>().ok()?;
    let s = chunks.next()?.strip_suffix('s')?.parse::<f64>().ok()?;
    if (estimate && chunks.next()? != "est")
        || chunks.next().is_some()
        || h > 2400
        || m >= 60
        || !s.is_finite()
        || !(0.0..60.0).contains(&s)
    {
        return None;
    }
    Duration::try_from_secs_f64(f64::from(h) * 3600.0 + f64::from(m) * 60.0 + s).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_real_bucket_and_progressive_examples_without_faking_completion() {
        let mut value = RenderProgress::preparing(1);
        value.read_line("[2026/Nov/29|16:58:25] [271 MB] Rendering image...: 41.00% [ 0h  0m  0.2s] [ 0h  0m  0.3s est] [0 MB resman] [0 MB texman]");
        assert_eq!(value.phase, Phase::Rendering);
        assert_eq!(value.percent, Some(41.0));
        assert_eq!(value.elapsed, Some(Duration::from_millis(200)));
        assert_eq!(value.eta, Some(Duration::from_millis(300)));
        value.read_line("[2026/Nov/29|16:53:41] [652 MB] Rendering image (pass 9524): 83.58% [ 0h  0m  0.4s] [ 0h  0m  0.1s est] [0 MB resman] [0 MB texman]");
        assert_eq!(value.percent, Some(83.58));
        value.read_line(
            "[2026/Nov/29|16:53:41] [652 MB] Rendering image (pass 9525): 100.00% [ 0h  0m  0.4s]",
        );
        assert_eq!(value.percent, Some(99.9));
        assert_eq!(value.eta, None);
        value.read_line(
            "[2026/Nov/29|16:53:41] [671 MB] Rendering image (pass 15200): done [ 0h  0m  0.4s]",
        );
        assert_eq!(value.phase, Phase::Saving);
        assert_eq!(value.percent, None);
        value.read_line("[2026/Nov/29|16:53:41] [652 MB] Rendering image...: 70% [ 0h  0m  1.0s]");
        assert_eq!(value.phase, Phase::Saving);
    }

    #[test]
    fn ignores_foreign_lines_out_of_range_percent_and_invalid_eta() {
        let mut value = RenderProgress::preparing(3);
        for line in [
            "Rendering image...: 99.99% [0h 0m 1.0s]",
            "[2026/Nov/29|16:53:41] [652 MB] Starting frame 4.",
            "[2026/Nov/29|16:53:41] [652 MB] Rendering image...: NaN% [0h 0m 1s]",
            "[2026/Nov/29|16:53:41] [652 MB] Rendering image...: 111% [0h 0m 1s]",
        ] {
            value.read_line(line);
        }
        assert_eq!(value, RenderProgress::preparing(3));
        value.read_line(
            "[2026/Nov/29|16:53:41] [652 MB] Rendering image...: 28% [0h 0m 1s] [0h 0m 3s weird]",
        );
        assert_eq!(value.percent, Some(28.0));
        assert_eq!(value.eta, None);
    }
}
