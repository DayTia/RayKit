//! Bounded Windows LZMS buffer codec. Cabinet.dll is a Windows system component.
use std::{ffi::c_void, io, ptr};
type Handle = *mut c_void;
const LZMS: u32 = 5;
const MAX: usize = 256 * 1024 * 1024;
#[link(name = "cabinet")]
unsafe extern "system" {
    fn CreateCompressor(a: u32, alloc: *const c_void, h: *mut Handle) -> i32;
    fn CreateDecompressor(a: u32, alloc: *const c_void, h: *mut Handle) -> i32;
    fn CloseCompressor(h: Handle) -> i32;
    fn CloseDecompressor(h: Handle) -> i32;
    fn Compress(h: Handle, source: *const u8, len: usize, out: *mut u8, cap: usize, written: *mut usize) -> i32;
    fn Decompress(h: Handle, source: *const u8, len: usize, out: *mut u8, cap: usize, written: *mut usize) -> i32;
}
struct Codec(Handle, bool);
impl Drop for Codec {
    fn drop(&mut self) { unsafe { if self.1 { CloseCompressor(self.0); } else { CloseDecompressor(self.0); } } }
}
impl Codec {
    fn open(encode: bool) -> io::Result<Self> {
        let mut h = ptr::null_mut();
        let ok = unsafe { if encode { CreateCompressor(LZMS, ptr::null(), &mut h) } else { CreateDecompressor(LZMS, ptr::null(), &mut h) } };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(Self(h, encode)) }
    }
}
fn malformed() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "Invalid or oversized RayKit setup payload") }
pub fn pack(data: &[u8]) -> io::Result<Vec<u8>> {
    if data.is_empty() || data.len() > MAX { return Err(malformed()); }
    let h = Codec::open(true)?;
    let mut n = 0;
    let status = unsafe { Compress(h.0, data.as_ptr(), data.len(), ptr::null_mut(), 0, &mut n) };
    if status == 0 && io::Error::last_os_error().raw_os_error() != Some(122) { return Err(io::Error::last_os_error()); }
    if n == 0 || n > MAX { return Err(malformed()); }
    let mut out = vec![0; n + 8];
    let ok = unsafe { Compress(h.0, data.as_ptr(), data.len(), out[8..].as_mut_ptr(), n, &mut n) };
    if ok == 0 { return Err(io::Error::last_os_error()); }
    out[..8].copy_from_slice(&(data.len() as u64).to_le_bytes());
    out.truncate(n + 8);
    Ok(out)
}
pub fn unpack(data: &[u8]) -> io::Result<Vec<u8>> {
    let (size, payload) = data.split_at_checked(8).ok_or_else(malformed)?;
    let n = usize::try_from(u64::from_le_bytes(size.try_into().map_err(|_| malformed())?)).map_err(|_| malformed())?;
    if n == 0 || n > MAX || payload.is_empty() || payload.len() > MAX { return Err(malformed()); }
    let h = Codec::open(false)?;
    let mut out = vec![0; n];
    let mut written = 0;
    let ok = unsafe { Decompress(h.0, payload.as_ptr(), payload.len(), out.as_mut_ptr(), n, &mut written) };
    if ok == 0 { return Err(io::Error::last_os_error()); }
    if written != n { return Err(malformed()); }
    Ok(out)
}
