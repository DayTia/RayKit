//! Stream a single-part EXR into preview-sized RGB storage, never a full image buffer.
use exr::prelude::*;
use std::{
    fs::File, io::{self, BufReader, Read, Seek, SeekFrom}, path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) const PREVIEW_EDGE: usize = 1536;
const MAX_BLOCK_BYTES: usize = 64 * 1024 * 1024;
const MAX_BLOCKS: usize = 1_000_000;

struct PreviewInput<'a> {
    file: File,
    cancel: &'a AtomicBool,
}
impl PreviewInput<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(io::Error::other("Preview cancelled."))
        } else {
            Ok(())
        }
    }
}
impl Read for PreviewInput<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        self.file.read(bytes)
    }
}
impl Seek for PreviewInput<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.check()?;
        self.file.seek(position)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Pass {
    pub name: String,
    pub channels: [String; 4],
    pub color: bool,
}

pub(super) fn data_pass_name(name: &str) -> bool {
    let folded = name.to_ascii_lowercase();
    ["alpha", "normal", "position", "velocity", "motionvector", "cryptomatte",
        "objectid", "materialid", "rendermask", "zdepth", "depth", "worldpos", "sample rate"]
        .iter().any(|tag| folded.contains(tag))
}

pub(super) fn list_passes(path: &Path) -> Vec<Pass> {
    use std::collections::{BTreeMap, BTreeSet};
    let Ok(file) = File::open(path) else { return Vec::new(); };
    let mut input = BufReader::new(file);
    let Ok(_) = crate::exr_windows::preview_layout(&mut input) else { return Vec::new(); };
    if input.rewind().is_err() { return Vec::new(); }
    let Ok(metadata) = exr::meta::MetaData::read_from_buffered(input.take(256 * 1024), false)
        else { return Vec::new(); };
    let [header] = metadata.headers.as_slice() else { return Vec::new(); };
    if header.channels.list.len() > 128 { return Vec::new(); }
    let names: BTreeSet<_> = header.channels.list.iter()
        .filter(|channel| channel.sampling == Vec2(1, 1))
        .map(|channel| channel.name.to_string()).collect();
    let mut rgb = BTreeMap::new();
    let mut consumed = BTreeSet::new();
    for channel in &names {
        let Some(group) = channel.strip_suffix(".R") else { continue; };
        let g = format!("{group}.G");
        let b = format!("{group}.B");
        if !names.contains(&g) || !names.contains(&b) { continue; }
        let a = format!("{group}.A");
        consumed.extend([channel.clone(), g.clone(), b.clone(), a.clone()]);
        rgb.insert(group, Pass {
            name: group.to_owned(),
            channels: [channel.clone(), g, b, a],
            color: !data_pass_name(group),
        });
    }
    let scalar = names.iter().filter(|name| !matches!(name.as_str(), "R" | "G" | "B") && !consumed.contains(*name))
        .map(|name| Pass {
            name: if name == "A" { "Alpha".into() } else { name.clone() },
            channels: [name.clone(), name.clone(), name.clone(), String::new()],
            color: false,
        });
    rgb.into_values().chain(scalar).collect()
}

pub(super) fn thumbnail_size(original: [u32; 2]) -> [usize; 2] {
    let full = original.map(|n| n as usize);
    let longest = full[0].max(full[1]).max(1);
    if longest <= PREVIEW_EDGE { return full; }
    full.map(|n| ((n * PREVIEW_EDGE + longest / 2) / longest).max(1))
}

pub(super) fn decode(
    path: &Path, original: [u32; 2], size: [usize; 2], cancel: &AtomicBool,
    channels: [&str; 4],
) -> std::result::Result<Vec<f32>, String> {
    let file = File::open(path).map_err(|e| format!("Can't open EXR: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Choose a regular EXR file.".into());
    }
    let mut input = BufReader::new(PreviewInput { file, cancel });
    let (checked_size, _) = crate::exr_windows::preview_layout(&mut input)
        .map_err(|e| format!("Can't read EXR preview layout: {e}"))?;
    input.rewind().map_err(|e| e.to_string())?;
    let metadata = exr::meta::MetaData::read_from_buffered(&mut input, false)
        .map_err(|e| format!("Can't read EXR metadata: {e}"))?;
    let [header] = metadata.headers.as_slice() else {
        return Err("This preview needs a single-part EXR.".into());
    };
    let display = header.shared_attributes.display_window;
    let data = header.data_window();
    let display_size = [display.size.width(), display.size.height()];
    if header.deep || checked_size != original || display_size != original.map(|n| n as usize)
        || size.contains(&0)
        || (0..2).any(|axis| size[axis] > PREVIEW_EDGE || size[axis] > display_size[axis])
        || header.channels.list.len() > 128
        || header.chunk_count > MAX_BLOCKS
        || header.max_block_byte_size() > MAX_BLOCK_BYTES
    {
        return Err("This EXR layout exceeds the interactive preview budget.".into());
    }
    let offset = [
        i64::from(data.position.x()) - i64::from(display.position.x()),
        i64::from(data.position.y()) - i64::from(display.position.y()),
    ];
    // Map each thumbnail pixel to one source sample. Keep a bounded lookup
    // table per axis, including crop/overscan relative to the display origin.
    let sample: [Vec<Option<usize>>; 2] = std::array::from_fn(|axis| {
        let (full, scaled) = (display_size[axis], size[axis]);
        let mut map = vec![None; full];
        for i in 0..scaled {
            map[((2 * i + 1) * full) / (2 * scaled)] = Some(i);
        }
        map
    });
    input.rewind().map_err(|e| e.to_string())?;
    let index = move |pos: Vec2<usize>| {
        let locate = |axis: usize, source: usize| -> Option<usize> {
            let i = usize::try_from(source as i64 + offset[axis]).ok()?;
            sample[axis].get(i).copied().flatten()
        };
        Some((locate(1, pos.y())? * size[0] + locate(0, pos.x())?) * 4)
    };
    let values = if channels[0] == channels[1] {
        read().no_deep_data().largest_resolution_level().specific_channels()
            .required(channels[0])
            .collect_pixels(
                move |_res, _channels| vec![0.0f32; size[0] * size[1] * 4],
                move |pixels, pos, (v,): (f32,)| {
                    if let Some(i) = index(pos) { pixels[i..i + 4].copy_from_slice(&[v, v, v, 1.]); }
                })
            .first_valid_layer().all_attributes().non_parallel().from_buffered(input)
            .map(|image| image.layer_data.channel_data.pixels)
    } else {
        read().no_deep_data().largest_resolution_level().specific_channels()
            .required(channels[0]).required(channels[1]).required(channels[2])
            .optional(channels[3], 1.0f32)
            .collect_pixels(
                move |_res, _channels| vec![0.0f32; size[0] * size[1] * 4],
                move |pixels, pos, (r, g, b, a): (f32, f32, f32, f32)| {
                    if let Some(i) = index(pos) { pixels[i..i + 4].copy_from_slice(&[r, g, b, a]); }
                })
            .first_valid_layer().all_attributes().non_parallel().from_buffered(input)
            .map(|image| image.layer_data.channel_data.pixels)
    }.map_err(|e| format!("Can't decode EXR preview: {e}"))?;
    if cancel.load(Ordering::Acquire) {
        return Err("Preview cancelled.".into());
    }
    Ok(values)
}
