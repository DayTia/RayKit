//! RayKit's proposed helper interchange, not a VRMesh decoder.
use std::io::{self, Read};

const MAGIC: [u8; 8] = *b"RKPG\x01\0\0\0";
const MAX_VERTICES: usize = 12_000;
const MAX_TRIANGLES: usize = 8_000;

#[derive(Debug, PartialEq)]
struct Preview {
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

fn malformed(detail: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}

fn word(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn decode(mut input: impl Read) -> io::Result<Preview> {
    let mut magic = [0; 8];
    input.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(malformed("Unrecognized preview format or version"));
    }
    let vertices = word(&mut input)? as usize;
    let faces = word(&mut input)? as usize;
    if !(3..=MAX_VERTICES).contains(&vertices) || !(1..=MAX_TRIANGLES).contains(&faces) {
        return Err(malformed(
            "Empty preview or preview over the viewport limit",
        ));
    }
    let mut positions = Vec::with_capacity(vertices);
    for _ in 0..vertices {
        let p = [
            f32::from_bits(word(&mut input)?),
            f32::from_bits(word(&mut input)?),
            f32::from_bits(word(&mut input)?),
        ];
        if !p.iter().all(|v| v.is_finite()) {
            return Err(malformed("Non-finite preview coordinate"));
        }
        positions.push(p);
    }
    let mut triangles = Vec::with_capacity(faces);
    for _ in 0..faces {
        let ids = [word(&mut input)?, word(&mut input)?, word(&mut input)?];
        if ids.iter().any(|&id| id as usize >= vertices)
            || ids[0] == ids[1]
            || ids[1] == ids[2]
            || ids[2] == ids[0]
        {
            return Err(malformed("Invalid preview triangle indices"));
        }
        triangles.push(ids);
    }
    if input.bytes().next().transpose()?.is_some() {
        return Err(malformed("Trailing preview bytes"));
    }
    Ok(Preview {
        positions,
        triangles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        for n in [3u32, 1] {
            bytes.extend(n.to_le_bytes());
        }
        for n in [-2.5f32, 0., 0., 4., 0., 0., 0., 3., 1.] {
            bytes.extend(n.to_le_bytes());
        }
        for n in [2u32, 0, 1] {
            bytes.extend(n.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn preserves_coordinates_and_authored_winding() {
        let mesh = decode(fixture().as_slice()).unwrap();
        assert_eq!(mesh.positions, [[-2.5, 0., 0.], [4., 0., 0.], [0., 3., 1.]]);
        assert_eq!(mesh.triangles, [[2, 0, 1]]);
    }

    #[test]
    fn rejects_truncation_extensions_and_wrong_version() {
        let mut bytes = fixture();
        for n in 0..bytes.len() {
            assert_eq!(
                decode(&bytes[..n]).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        bytes.push(0);
        assert!(decode(bytes.as_slice()).is_err());
        bytes.pop();
        bytes[4] = 2;
        assert!(decode(bytes.as_slice()).is_err());
    }

    #[test]
    fn rejects_empty_or_oversized_counts_before_reading_body() {
        for (offset, count) in [(8, 0u32), (8, 12_001), (12, 0), (12, 8_001), (12, u32::MAX)] {
            let mut bytes = fixture();
            bytes[offset..offset + 4].copy_from_slice(&count.to_le_bytes());
            assert_eq!(
                decode(&bytes[..16]).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn rejects_negative_out_of_range_and_duplicate_indices() {
        for index in [u32::MAX, 3, 0] {
            let mut bytes = fixture();
            bytes[52..56].copy_from_slice(&index.to_le_bytes());
            assert!(decode(bytes.as_slice()).is_err());
        }
    }

    #[test]
    fn rejects_non_finite_positions() {
        for coordinate in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut bytes = fixture();
            bytes[16..20].copy_from_slice(&coordinate.to_le_bytes());
            assert!(decode(bytes.as_slice()).is_err());
        }
    }
}
