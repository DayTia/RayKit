//! Legacy VRST output contract. Verify bounded Deep EXR metadata, never flatten samples.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compression {
    #[default]
    Zips,
    Uncompressed,
    Rle,
}

impl Compression {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Zips => "ZIPS",
            Self::Uncompressed => "Uncompressed",
            Self::Rle => "RLE",
        }
    }
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Self::Zips => "-compression=2",
            Self::Uncompressed => "-compression=0",
            Self::Rle => "-compression=1",
        }
    }
    fn id(self) -> u8 {
        match self {
            Self::Zips => 2,
            Self::Uncompressed => 0,
            Self::Rle => 1,
        }
    }
    pub(crate) fn verify(self, path: &Path) -> Result<(), String> {
        let actual = verify_header(File::open(path).map_err(|e| format!("Cannot open the result: {e}"))?)
            .map_err(|e| format!("The converter did not produce a verifiable deep scanline EXR: {e}. Nothing was published."))?;
        if actual != self.id() {
            return Err(format!(
                "The Deep EXR did not use the requested {} compression. Nothing was published.",
                self.label()
            ));
        }
        Ok(())
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid deep header or chunk table",
    )
}
fn u32le(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn u64le(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}
fn cstr(r: &mut impl BufRead, b: &mut Vec<u8>) -> io::Result<()> {
    b.clear();
    r.take(256).read_until(0, b)?;
    if b.pop() != Some(0) {
        return Err(invalid());
    }
    Ok(())
}

fn verify_header(mut file: File) -> io::Result<u8> {
    const HEADER_LIMIT: u64 = 256 * 1024;
    const MAX_CHUNKS: u32 = 262_144;
    let size = file.metadata()?.len();
    let mut r = BufReader::new((&mut file).take(HEADER_LIMIT));
    if u32le(&mut r)? != 20_000_630 || u32le(&mut r)? & !0x400 != 0x802 {
        return Err(invalid());
    }
    let mut kind = Vec::new();
    let mut key = Vec::new();
    let (mut deep, mut compression, mut chunks, mut rows) = (false, None, None, None);
    loop {
        cstr(&mut r, &mut key)?;
        if key.is_empty() {
            break;
        }
        cstr(&mut r, &mut kind)?;
        let len = u32le(&mut r)?;
        match key.as_slice() {
            b"type" => {
                if deep || kind != b"string" || len != 12 {
                    return Err(invalid());
                }
                let mut b = [0; 12];
                r.read_exact(&mut b)?;
                if &b != b"deepscanline" {
                    return Err(invalid());
                }
                deep = true;
            }
            b"compression" => {
                if compression.is_some() || kind != b"compression" || len != 1 {
                    return Err(invalid());
                }
                let mut b = [0; 1];
                r.read_exact(&mut b)?;
                compression = Some(b[0]);
            }
            b"chunkCount" => {
                if chunks.is_some() || kind != b"int" || len != 4 {
                    return Err(invalid());
                }
                chunks = Some(u32le(&mut r)?);
            }
            b"dataWindow" => {
                if rows.is_some() || kind != b"box2i" || len != 16 {
                    return Err(invalid());
                }
                let x0 = u32le(&mut r)? as i32;
                let y0 = u32le(&mut r)? as i32;
                let x1 = u32le(&mut r)? as i32;
                let y1 = u32le(&mut r)? as i32;
                if x1 < x0 || y1 < y0 {
                    return Err(invalid());
                }
                rows = Some(i64::from(y1) - i64::from(y0) + 1);
            }
            _ => {
                if io::copy(&mut (&mut r).take(len.into()), &mut io::sink())? != u64::from(len) {
                    return Err(invalid());
                }
            }
        }
    }
    let compression = compression.filter(|id| *id <= 2).ok_or_else(invalid)?;
    let rows = rows.ok_or_else(invalid)?;
    let chunks = chunks
        .filter(|n| (1..=MAX_CHUNKS).contains(n) && i64::from(*n) == rows)
        .ok_or_else(invalid)?;
    if !deep {
        return Err(invalid());
    }
    let header_end = HEADER_LIMIT - r.get_ref().limit() - r.buffer().len() as u64;
    drop(r);
    let first_allowed = header_end + u64::from(chunks) * 8;
    if first_allowed >= size {
        return Err(invalid());
    }
    file.seek(SeekFrom::Start(header_end))?;
    let mut r = BufReader::new(&mut file);
    let mut min = u64::MAX;
    let mut max = 0;
    for _ in 0..chunks {
        let offset = u64le(&mut r)?;
        if offset < first_allowed || offset > size.saturating_sub(28) {
            return Err(invalid());
        }
        min = min.min(offset);
        max = max.max(offset);
    }
    for offset in [min, max] {
        r.seek(SeekFrom::Start(offset))?;
        let _y = u32le(&mut r)?;
        let counts = u64le(&mut r)?;
        let sample_data = u64le(&mut r)?;
        let _unpacked = u64le(&mut r)?;
        if counts == 0
            || counts
                .checked_add(sample_data)
                .is_none_or(|n| n > size - offset - 28)
        {
            return Err(invalid());
        }
    }
    Ok(compression)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn miniature(c: u8) -> Vec<u8> {
        fn attr(h: &mut Vec<u8>, key: &[u8], kind: &[u8], bytes: &[u8]) {
            h.extend(key);
            h.push(0);
            h.extend(kind);
            h.push(0);
            h.extend((bytes.len() as u32).to_le_bytes());
            h.extend(bytes);
        }
        let mut h = 20_000_630_u32.to_le_bytes().to_vec();
        h.extend(0x802_u32.to_le_bytes());
        attr(&mut h, b"type", b"string", b"deepscanline");
        attr(&mut h, b"compression", b"compression", &[c]);
        attr(&mut h, b"chunkCount", b"int", &1_u32.to_le_bytes());
        attr(&mut h, b"dataWindow", b"box2i", &[0; 16]);
        h.push(0);
        h.extend((h.len() as u64 + 8).to_le_bytes());
        h.extend(0_u32.to_le_bytes());
        h.extend(4_u64.to_le_bytes());
        h.extend(8_u64.to_le_bytes());
        h.extend(8_u64.to_le_bytes());
        h.extend(2_u32.to_le_bytes());
        h.extend(1.0_f32.to_le_bytes());
        h.extend(2.0_f32.to_le_bytes());
        h
    }

    #[test]
    fn validates_deep_type_compression_offsets_and_physical_payload() {
        let dir = std::env::temp_dir().join(format!(
            "raykit-deep-header-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let p = dir.join("synthetic.exr");
        let bytes = miniature(0);
        for (mut b, format_ok) in [
            (bytes.clone(), true),
            (bytes[..bytes.len() - 2].to_vec(), false),
            (bytes.clone(), false),
        ] {
            if !format_ok && b.len() == bytes.len() {
                b[5] = 0;
            }
            let mut f = File::create(&p).unwrap();
            f.write_all(&b).unwrap();
            drop(f);
            assert_eq!(Compression::Uncompressed.verify(&p).is_ok(), format_ok);
            assert!(Compression::Zips.verify(&p).is_err());
        }
        std::fs::remove_file(&p).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
