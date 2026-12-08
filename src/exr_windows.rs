//! Bounded structural check for an NVIDIA EXR 2× output. No pixels are decoded.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

const LIMIT: u64 = 256 * 1024;
const MAGIC: u32 = 20000630;
#[derive(Clone, Copy, Debug)]
struct Windows {
    display: [i32; 4],
    data: [i32; 4],
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "expected a single-part non-deep EXR header with valid display and data windows",
    )
}
fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    input.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn terminated(input: &mut impl BufRead, buffer: &mut Vec<u8>) -> io::Result<()> {
    buffer.clear();
    input.take(256).read_until(0, buffer)?;
    if buffer.pop() != Some(0) {
        return Err(invalid());
    }
    Ok(())
}
fn boxes(input: impl Read) -> io::Result<Windows> {
    Ok(header(input)?.0)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PreviewLayers {
    pub denoiser: bool,
    pub effects: bool,
}

pub fn has_denoiser_layer(path: &Path) -> io::Result<bool> {
    Ok(preview_layers(path)?.denoiser)
}

pub fn preview_layers(path: &Path) -> io::Result<PreviewLayers> {
    Ok(header(File::open(path)?)?.1)
}

/// Check the bounded header before handing an untrusted large file to the EXR reader.
pub(crate) fn preview_layout(input: impl Read) -> io::Result<([u32; 2], PreviewLayers)> {
    let (windows, layers) = header(input)?;
    for dims in [size(windows.display), size(windows.data)] {
        if dims.into_iter().any(|edge| !(1..=32_768).contains(&edge))
            || dims[0] * dims[1] > 268_435_456
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                "EXR canvas or data window exceeds the preview budget (32,768 pixels per edge; 256 Mi pixels)"));
        }
    }
    Ok((size(windows.display).map(|edge| edge as u32), layers))
}

fn header(input: impl Read) -> io::Result<(Windows, PreviewLayers)> {
    let mut reader = BufReader::new(input.take(LIMIT));
    if number(&mut reader)? != MAGIC {
        return Err(invalid());
    }
    let flags = number(&mut reader)?;
    // Tiled and long names are understood; deep or multipart require different semantics.
    if flags & !0x600 != 2 {
        return Err(invalid());
    }
    let mut name = Vec::with_capacity(64);
    let mut kind = Vec::with_capacity(16);
    let (mut display, mut data) = (None, None);
    let mut denoiser = 0u8;
    let mut effects = 0u8;
    loop {
        terminated(&mut reader, &mut name)?;
        if name.is_empty() {
            break;
        }
        terminated(&mut reader, &mut kind)?;
        let length = u64::from(number(&mut reader)?);
        if length > LIMIT {
            return Err(invalid());
        }
        if name == b"channels" {
            if kind != b"chlist" {
                return Err(invalid());
            }
            let mut list = BufReader::new(reader.by_ref().take(length));
            let mut channel = Vec::with_capacity(64);
            loop {
                terminated(&mut list, &mut channel)?;
                if channel.is_empty() {
                    break;
                }
                let mut description = [0u8; 16];
                list.read_exact(&mut description)?;
                match channel.as_slice() {
                    b"denoiser.R" => denoiser |= 1,
                    b"denoiser.G" => denoiser |= 2,
                    b"denoiser.B" => denoiser |= 4,
                    b"effectsResult.R" => effects |= 1,
                    b"effectsResult.G" => effects |= 2,
                    b"effectsResult.B" => effects |= 4,
                    _ => {}
                }
            }
            if !list.fill_buf()?.is_empty() || list.get_ref().limit() != 0 {
                return Err(invalid());
            }
            continue;
        }
        let target = match name.as_slice() {
            b"displayWindow" => Some(&mut display),
            b"dataWindow" => Some(&mut data),
            _ => None,
        };
        if let Some(target) = target {
            if kind != b"box2i" || length != 16 || target.is_some() {
                return Err(invalid());
            }
            let mut box2i = [0i32; 4];
            for axis in &mut box2i {
                *axis = number(&mut reader)? as i32;
            }
            *target = Some(box2i);
        } else if io::copy(&mut reader.by_ref().take(length), &mut io::sink())? != length {
            return Err(invalid());
        }
    }
    let windows = Windows {
        display: display.ok_or_else(invalid)?,
        data: data.ok_or_else(invalid)?,
    };
    if size(windows.display).contains(&0) || size(windows.data).contains(&0) {
        return Err(invalid());
    }
    Ok((windows, PreviewLayers { denoiser: denoiser == 7, effects: effects == 7 }))
}
fn size([x0, y0, x1, y1]: [i32; 4]) -> [i64; 2] {
    [
        (i64::from(x1) - i64::from(x0) + 1).max(0),
        (i64::from(y1) - i64::from(y0) + 1).max(0),
    ]
}
fn check(source: Windows, generated: Windows) -> Result<(), String> {
    let expected_display = size(source.display).map(|edge| edge * 2);
    let expected_data = size(source.data).map(|edge| edge * 2);
    let actual_display = size(generated.display);
    let actual_data = size(generated.data);
    // Preserve the doubled source coverage relative to the display origin,
    // including when the source is itself a render region or has overscan.
    let covers = (0..2).all(|axis| {
        let old_origin = i64::from(source.display[axis]);
        let new_origin = i64::from(generated.display[axis]);
        let lower = new_origin + 2 * (i64::from(source.data[axis]) - old_origin);
        let upper = new_origin + 2 * (i64::from(source.data[axis + 2]) - old_origin) + 1;
        i64::from(generated.data[axis]) <= lower && i64::from(generated.data[axis + 2]) >= upper
    });
    if actual_display != expected_display || !covers {
        return Err(format!(
            "NVIDIA 2× returned a {} × {} canvas with {} × {} pixels, expected a {} × {} canvas and at least {} × {} pixels. No result was published. Try the original V-Ray VRIMG, or turn 2× off.",
            actual_display[0],
            actual_display[1],
            actual_data[0],
            actual_data[1],
            expected_display[0],
            expected_display[1],
            expected_data[0],
            expected_data[1]
        ));
    }
    Ok(())
}
pub struct UpscaleSource(Windows);

impl UpscaleSource {
    pub fn inspect(path: &Path) -> Result<Self, String> {
        File::open(path)
            .and_then(boxes)
            .map(Self)
            .map_err(|e| format!("Can't verify NVIDIA 2× source: {e}. No result was published."))
    }

    pub fn verify(&self, output: &Path) -> Result<(), String> {
        let generated = File::open(output)
            .and_then(boxes)
            .map_err(|e| format!("Can't verify NVIDIA 2× result: {e}. No result was published."))?;
        check(self.0, generated)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) fn fixture(display: [i32; 4], data: [i32; 4]) -> Vec<u8> {
        let mut bytes = Vec::from(MAGIC.to_le_bytes());
        bytes.extend(2u32.to_le_bytes());
        for (name, window) in [
            (b"displayWindow\0".as_slice(), display),
            (b"dataWindow\0".as_slice(), data),
        ] {
            bytes.extend(name);
            bytes.extend(b"box2i\0");
            bytes.extend(16u32.to_le_bytes());
            for value in window {
                bytes.extend(value.to_le_bytes());
            }
        }
        bytes.push(0);
        bytes
    }
    #[test]
    fn windows_are_checked_not_just_the_canvas() {
        let old = [0, 0, 127, 95];
        let scaled = [0, 0, 255, 191];
        let source = boxes(fixture(old, old).as_slice()).unwrap();
        let verified = boxes(fixture(scaled, scaled).as_slice()).unwrap();
        assert!(check(source, verified).is_ok());
        let underfilled = boxes(fixture(scaled, old).as_slice()).unwrap();
        let error = check(source, underfilled).unwrap_err();
        assert!(error.contains("256 × 192 canvas with 128 × 96 pixels"));
        let cropped = boxes(fixture(old, [16, 16, 31, 31]).as_slice()).unwrap();
        let valid_cropped = boxes(fixture(scaled, [32, 32, 63, 63]).as_slice()).unwrap();
        assert!(check(cropped, valid_cropped).is_ok());
    }
    #[test]
    fn invalid_and_multipart_headers_are_not_successes() {
        assert!(boxes(&[0u8; 16][..]).is_err());
        let mut data = fixture([0, 0, 99, 99], [0, 0, 99, 99]);
        data[5] = 16;
        assert!(boxes(data.as_slice()).is_err());
        data[5] = 0;
        data.pop();
        assert!(boxes(data.as_slice()).is_err());
    }
}
