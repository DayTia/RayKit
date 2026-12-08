//! Read-only metadata via the selected installed Chaos utility; no VRIMG decoding here.
use super::{
    Event, MAX_EVENT_BUFFER, Stage, Tool, absolute, cancel_check, extension, has_wildcards,
    is_executable, monitor,
};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Channel {
    pub name: String,
    pub kind: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    pub dimensions: Option<[u32; 2]>,
    pub total_channels: Option<usize>,
    pub channels: Vec<Channel>,
}
pub struct Inspection {
    pub cancel: Arc<AtomicBool>,
    pub result: Receiver<Result<Metadata, String>>,
}

impl Metadata {
    fn parse(lines: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut result = Self::default();
        let mut channels = false;
        for line in lines {
            let line = line.trim();
            if let Some(info) = line.strip_prefix("Resolution: ") {
                result.dimensions = info
                    .split_once('x')
                    .and_then(|(w, h)| {
                        Some([w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?])
                    })
                    .filter(|size| size.iter().all(|v| *v > 0));
            } else if let Some(n) = line.strip_prefix("Number of channels: ") {
                result.total_channels = n.trim().parse().ok();
                channels = true;
            } else if channels && line.starts_with('"') && result.channels.len() < 128 {
                if let Some((name, kind)) = line
                    .strip_prefix('"')
                    .and_then(|line| line.rsplit_once("\";"))
                    .and_then(|(name, kind)| {
                        let kind = kind.trim().strip_prefix("type: ")?;
                        Some((name, kind.split(';').next()?.trim()))
                    })
                {
                    result.channels.push(Channel {
                        name: name.to_owned(),
                        kind: kind.chars().take(80).collect(),
                    });
                }
            } else if line.ends_with("information:") {
                channels = false;
            }
        }
        if result.dimensions.is_none() && result.total_channels.is_none() {
            return Err("V-Ray returned no usable image metadata.".into());
        }
        Ok(result)
    }
}

pub fn start(exe: PathBuf, input: PathBuf) -> Result<Inspection, String> {
    let exe = absolute(&exe)?;
    if !is_executable(Tool::Vrimg, &exe) {
        return Err("Choose a V-Ray installation containing vrimg2exr.".into());
    }
    let input = absolute(&input)?;
    if !input.is_file() || extension(&input) != "vrimg" || has_wildcards(&input) {
        return Err("Choose one existing .vrimg file to inspect.".into());
    }
    let (send, result) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker = Arc::clone(&cancel);
    thread::Builder::new().name("raykit-vrimg-info".into()).spawn(move || {
        let report=(|| {
            cancel_check(&worker)?;
            let stage=Stage::new(&std::env::temp_dir()).map_err(|e|format!("Could not prepare inspection: {e}"))?;
            let mut cmd=Command::new(&exe);
            cmd.args(["-info"]).arg(&input).current_dir(&stage.0).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let child=cmd.spawn().map_err(|e|format!("Could not start V-Ray image inspection: {e}"))?;
            let (tx, rx)=mpsc::sync_channel(MAX_EVENT_BUFFER);
            let (status,_)=monitor(child,&worker,&tx,None,None,Some(Instant::now()+Duration::from_secs(15)))?;
            if !status.success() {
                return Err(format!("V-Ray could not inspect this VRIMG ({status}). No output was written by RayKit."));
            }
            cancel_check(&worker)?;
            Metadata::parse(rx.try_iter().filter_map(|e|match e{Event::Log(s) if !s.starts_with("Error output: ")=>Some(s),_=>None}))
        })();
        let _=send.send(report);
    }).map_err(|e|format!("Could not start the inspection worker: {e}"))?;
    Ok(Inspection { cancel, result })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vendor_metadata_without_camera_as_a_channel() {
        let output = [
            "File \"D:/fixture.vrimg\":",
            "  Resolution: 96 x 64",
            "  Number of channels: 2",
            "    \"RGB color\";  type: RGB color; alias: unknown",
            "    \"Alpha\";  type: RGB color; alias: unknown",
            "  Camera information:",
            "    \"unexpected\"; type: not a channel;",
        ];
        let result = Metadata::parse(output.into_iter().map(str::to_string)).unwrap();
        assert_eq!(result.dimensions, Some([96, 64]));
        assert_eq!(result.total_channels, Some(2));
        assert_eq!(result.channels[1].name, "Alpha");
        assert_eq!(result.channels.len(), 2);
        assert!(Metadata::parse(["usage: vrimg2exr"].into_iter().map(str::to_string)).is_err());
    }
}
