use std::{
    ffi::OsString,
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassName(String);
impl PassName {
    pub fn new(text: &str) -> Option<Self> {
        let good = !text.is_empty()
            && text.len() <= 256
            && text.trim() == text
            && !text.starts_with('-')
            && !text.chars().any(|c| c.is_control() || matches!(c, '"'));
        good.then(|| Self(text.into()))
    }
    pub fn text(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compression {
    #[default]
    Default,
    None,
    Zip,
    Zips,
    Piz,
}
impl Compression {
    pub const CHOICES: [Self; 5] = [Self::Default, Self::None, Self::Zip, Self::Zips, Self::Piz];
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "V-Ray default",
            Self::None => "Uncompressed",
            Self::Zip => "ZIP",
            Self::Zips => "ZIPS",
            Self::Piz => "PIZ",
        }
    }
    pub(crate) fn cli(&self) -> Option<(&'static str, u8)> {
        match self {
            Self::Default => None,
            Self::None => Some(("none", 0)),
            Self::Zips => Some(("zips", 2)),
            Self::Zip => Some(("zip", 3)),
            Self::Piz => Some(("piz", 4)),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Export {
    pub pass: Option<PassName>,
    pub compression: Compression,
    pub half: bool,
}
impl Export {
    pub fn append_args(&self, args: &mut Vec<OsString>) {
        if let Some(pass) = &self.pass {
            args.extend([OsString::from("-channel"), OsString::from(pass.text())]);
        }
        if let Some((keyword, _)) = self.compression.cli() {
            args.extend(["-compression".into(), keyword.into()]);
        }
        if self.half {
            args.push("-half".into());
        }
    }

    pub fn verify_explicit_output(&self, path: &Path) -> Result<(), String> {
        if self == &Self::default() {
            return Ok(());
        }
        let expected = self.compression.cli().map(|(_, id)| id);
        let actual = read_exr_header(path).map_err(|e| {
            format!("V-Ray did not produce a verifiable OpenEXR: {e}. No output was replaced.")
        })?;
        if let Some(id) = expected
            && id != actual.compression
        {
            return Err(format!(
                "The EXR did not use the requested {} compression. RayKit kept existing files unchanged.",
                self.compression.label()
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct ExrHeader {
    pub compression: u8,
    pub tiled: bool,
    pub tile_desc: Option<([u32; 2], u8)>,
    pub uniform_pixel_type: Option<u32>,
}

pub(crate) fn read_exr_header(path: &Path) -> io::Result<ExrHeader> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid or unsupported EXR header",
        )
    };
    let mut f = BufReader::new(File::open(path)?.take(256 * 1024));
    let mut b = [0u8; 4];
    f.read_exact(&mut b)?;
    if b != [0x76, 0x2f, 0x31, 0x01] {
        return Err(invalid());
    }
    f.read_exact(&mut b)?;
    // Expected converter output is single-part, non-deep. Permit long
    // attribute names and the tiled bit without assuming a decoder.
    let version = u32::from_le_bytes(b);
    if version & !0x600 != 2 {
        return Err(invalid());
    }
    let mut name = Vec::new();
    let mut kind = Vec::new();
    let mut found = None;
    let mut tile_desc = None;
    let mut uniform_pixel_type = None;
    let mut saw_channels = false;
    let get_string = |f: &mut BufReader<io::Take<File>>, out: &mut Vec<u8>| -> io::Result<()> {
        out.clear();
        f.take(256).read_until(0, out)?;
        if out.pop() != Some(0) {
            return Err(invalid());
        }
        Ok(())
    };
    loop {
        get_string(&mut f, &mut name)?;
        if name.is_empty() {
            break;
        }
        get_string(&mut f, &mut kind)?;
        f.read_exact(&mut b)?;
        let size = u64::from(u32::from_le_bytes(b));
        if name == b"compression" {
            if kind != b"compression" || size != 1 || found.is_some() {
                return Err(invalid());
            }
            let mut compression = [0u8];
            f.read_exact(&mut compression)?;
            found = Some(compression[0]);
        } else if name == b"tiles" {
            if kind != b"tiledesc" || size != 9 || tile_desc.is_some() {
                return Err(invalid());
            }
            let mut desc = [0; 9];
            f.read_exact(&mut desc)?;
            let width = u32::from_le_bytes(desc[0..4].try_into().unwrap());
            let height = u32::from_le_bytes(desc[4..8].try_into().unwrap());
            if width == 0 || height == 0 || desc[8] & !0x13 != 0 || desc[8] & 0xf > 2 {
                return Err(invalid());
            }
            tile_desc = Some(([width, height], desc[8] & 0xf));
        } else if name == b"channels" {
            if kind != b"chlist" || size > 256 * 1024 || saw_channels {
                return Err(invalid());
            }
            let mut payload = vec![0; size as usize];
            f.read_exact(&mut payload)?;
            let mut tail = payload.as_slice();
            let mut any = false;
            let mut pixel_type = None;
            let mut uniform = true;
            while let Some(end) = tail.iter().position(|&b| b == 0) {
                if end == 0 {
                    break;
                }
                let Some((entry, next)) = tail[end + 1..].split_at_checked(16) else {
                    return Err(invalid());
                };
                any = true;
                let current = u32::from_le_bytes(entry[..4].try_into().unwrap());
                if current > 2 {
                    return Err(invalid());
                }
                uniform &= *pixel_type.get_or_insert(current) == current;
                tail = next;
            }
            if !any || tail != [0] {
                return Err(invalid());
            }
            saw_channels = true;
            uniform_pixel_type = pixel_type.filter(|_| uniform);
        } else if io::copy(&mut f.by_ref().take(size), &mut io::sink())? != size {
            return Err(invalid());
        }
    }
    // Require data beyond the closing header byte, without decoding pixels.
    f.read_exact(&mut b)?;
    Ok(ExrHeader {
        compression: found.ok_or_else(invalid)?,
        tiled: version & 0x200 != 0,
        tile_desc,
        uniform_pixel_type,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_requested_compression_and_refuses_invalid_result() {
        let mut bytes = vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0];
        bytes.extend_from_slice(b"compression\0compression\0\x01\x00\x00\x00\x04\0data");
        let tmp = std::env::temp_dir().join(format!(
            "raykit-compression-{}-{}.exr",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&tmp, &bytes).unwrap();
        let mut opts = Export {
            compression: Compression::Piz,
            ..Default::default()
        };
        assert!(opts.verify_explicit_output(&tmp).is_ok());
        opts.compression = Compression::Zip;
        assert!(
            opts.verify_explicit_output(&tmp)
                .unwrap_err()
                .contains("ZIP")
        );
        std::fs::write(&tmp, &bytes[..14]).unwrap();
        assert!(opts.verify_explicit_output(&tmp).is_err());
        std::fs::remove_file(&tmp).unwrap();
    }

    #[test]
    fn distinguishes_configured_export_from_default_and_keeps_name_literal() {
        for name in ["", "-other", "Alpha\n", "\"Alpha\"", " ZDepth"] {
            assert!(PassName::new(name).is_none());
        }
        let mut args = vec![];
        Export::default().append_args(&mut args);
        assert!(args.is_empty());
        Export {
            pass: PassName::new("RGB color"),
            compression: Compression::Piz,
            half: true,
        }
        .append_args(&mut args);
        assert_eq!(
            args,
            ["-channel", "RGB color", "-compression", "piz", "-half"].map(OsString::from)
        );
    }
}
