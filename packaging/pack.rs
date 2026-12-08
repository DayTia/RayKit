#[path = "../src/setup_codec.rs"]
mod codec;
use std::{env, fs, io};
fn main() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 2 { return Err(io::Error::other("Usage: raykit-pack <source> <output>")); }
    let raw = fs::read(&args[0])?;
    if raw.get(..2) != Some(b"MZ") { return Err(io::Error::other("The input is not a Windows EXE")); }
    let packed = codec::pack(&raw)?;
    if codec::unpack(&packed)? != raw { return Err(io::Error::other("Compression round-trip mismatch")); }
    println!("LZMS {} -> {} bytes ({:.1}%)", raw.len(), packed.len(), 100. * packed.len() as f64 / raw.len() as f64);
    fs::write(&args[1], packed)
}
