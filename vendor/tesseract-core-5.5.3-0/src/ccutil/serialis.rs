// Port of src/ccutil/serialis.h/.cpp — TFile, the in-memory stream used by
// every tessdata deserializer. Byte-for-byte compatible with the C++ fread
// semantics, including the automatic endianness swap.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

/// Simple buffered in-memory file, mirroring `tesseract::TFile`.
/// All Open* variants load the whole data into memory for reading.
#[derive(Debug, Default, Clone)]
pub struct TFile {
    data: Vec<u8>,
    offset: usize,
    is_writing: bool,
    swap: bool,
}

/// End-of-stream / truncation, mirroring the false-returns of C++ DeSerialize.
pub type Result<T> = std::result::Result<T, SerialError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SerialError {
    UnexpectedEof,
    /// A length prefix exceeded the sane element limit (>50_000_000).
    BadLength,
    /// `Open`/read of a file or archive entry failed.
    Io,
}

impl std::fmt::Display for SerialError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SerialError::UnexpectedEof => write!(f, "unexpected end of stream"),
            SerialError::BadLength => write!(f, "serialized length out of range"),
            SerialError::Io => write!(f, "io error"),
        }
    }
}
impl std::error::Error for SerialError {}

impl TFile {
    /// Read from an owned byte buffer (`Vec` so it can be reused by the caller
    /// later; matches `TFile::Open(const char *data, size_t size)`).
    pub fn open_bytes(data: Vec<u8>) -> Self {
        TFile {
            data,
            offset: 0,
            is_writing: false,
            swap: false,
        }
    }

    pub fn set_swap(&mut self, value: bool) {
        self.swap = value;
    }

    pub fn swap(&self) -> bool {
        self.swap
    }

    pub fn remaining_bytes(&self) -> usize {
        self.data.len().saturating_sub(self.offset)
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    /// `fseek(fp, 0, SEEK_SET)` — reset to start. Only legal in read mode.
    pub fn rewind(&mut self) {
        assert!(!self.is_writing, "Rewind while writing");
        self.offset = 0;
    }

    /// Switch to write mode. Mirrors `OpenWrite` with an internal buffer.
    pub fn open_write(&mut self) {
        self.offset = 0;
        self.is_writing = true;
        self.swap = false;
        self.data.clear();
    }

    /// Consume and return the written bytes (`CloseWrite` to memory).
    pub fn close_write_bytes(self) -> Vec<u8> {
        assert!(self.is_writing, "close_write while reading");
        self.data
    }

    // ---- raw byte access matching fread/fwrite ---------------------------

    /// `FRead` — copies up to `size*count` bytes, advancing the offset.
    /// Returns the number of *complete* items read (partial item is dropped),
    /// exactly like C++: `required_size = min(size*count, remaining); offset += required_size; return required_size/size`.
    fn f_read(&mut self, size: usize, count: usize) -> usize {
        assert!(size > 0);
        assert!(!self.is_writing, "f_read while writing");
        let remaining = self.data.len().saturating_sub(self.offset);
        let required = if count != 0 && size > usize::MAX / count {
            remaining
        } else {
            (size * count).min(remaining)
        };
        self.offset += required;
        required / size
    }

    fn f_write(&mut self, bytes: &[u8]) {
        assert!(self.is_writing, "f_write while not writing");
        self.data.extend_from_slice(bytes);
    }

    // ---- typed little-endian scalars (native == LE on all supported targets)

    /// `DeSerialize(T*)` for a fixed-size LE integer (size 1/2/4/8), swapping
    /// bytes when `swap_` is set.
    pub fn deserialize_int<T: IntBytes>(&mut self) -> Result<T> {
        let size = T::BYTES;
        let avail = self.data.len().saturating_sub(self.offset);
        if avail < size {
            self.offset = self.data.len();
            return Err(SerialError::UnexpectedEof);
        }
        let start = self.offset;
        self.offset += size;
        let mut b: [u8; 8] = [0; 8];
        b[..size].copy_from_slice(&self.data[start..start + size]);
        if self.swap && size != 1 {
            b[..size].reverse();
        }
        Ok(T::from_le_bytes_array(&b))
    }

    /// `Serialize(T*)` for a fixed-size LE integer, honoring the swap flag.
    pub fn serialize_int<T: IntBytes>(&mut self, value: T) {
        let b = value.to_le_bytes_array();
        let size = T::BYTES;
        let mut out = [0u8; 8];
        out[..size].copy_from_slice(&b[..size]);
        if self.swap && size != 1 {
            out[..size].reverse();
        }
        self.f_write(&out[..size]);
    }

    /// `DeSerializeSkip(size)`: read u32 len, skip `len*size` bytes.
    pub fn deserialize_skip(&mut self, item_size: usize) -> Result<()> {
        let len: u32 = self.deserialize_int()?;
        let bytes = match usize::try_from(len) {
            Ok(l) => l.checked_mul(item_size),
            Err(_) => None,
        };
        match bytes {
            Some(b) if self.skip(b) => Ok(()),
            _ => Err(SerialError::UnexpectedEof),
        }
    }

    /// `Skip(count)` — advance `count` bytes; false (and clamp) on overflow,
    /// matching the bounds behavior in C++ (offset clamps to data len on failure).
    pub fn skip(&mut self, count: usize) -> bool {
        let remaining = self.data.len().saturating_sub(self.offset);
        if count > remaining {
            self.offset = self.data.len();
            return false;
        }
        self.offset += count;
        true
    }

    /// `DeSerialize(std::string &)` — u32 LE length (swap-aware), then bytes.
    pub fn deserialize_string(&mut self) -> Result<String> {
        let size = self.deserialize_len()?;
        if size == 0 {
            return Ok(String::new());
        }
        let mut raw = vec![0u8; size];
        self.deserialize_bytes(&mut raw)?;
        Ok(String::from_utf8_lossy(&raw).into_owned())
    }

    /// `Serialize(const std::string &)`.
    pub fn serialize_string(&mut self, s: &str) {
        let size = s.len() as u32;
        self.serialize_int(size);
        if size > 0 {
            self.f_write(s.as_bytes());
        }
    }

    /// `DeSerialize(std::vector<char> &)` — u32 length + raw bytes.
    pub fn deserialize_bytes(&mut self, out: &mut [u8]) -> Result<()> {
        let got = self.f_read(1, out.len());
        if got != out.len() {
            return Err(SerialError::UnexpectedEof);
        }
        let start = self.offset - got;
        out.copy_from_slice(&self.data[start..start + got]);
        Ok(())
    }

    /// `DeSerialize(vector<T>&)` where T is POD (u8/u16/u32/i32/f32/i64) with a
    /// u32 count prefix — mirrors the templated `size > 50_000_000` guard and
    /// LE element reads. For POD vectors only.
    pub fn deserialize_pod_vec<T: IntBytes>(&mut self) -> Result<Vec<T>> {
        let size: u32 = self.deserialize_int()?;
        self.check_len(size)?;
        let size = size as usize;
        if size == 0 {
            return Ok(Vec::new());
        }
        let mut v = Vec::with_capacity(size);
        for _ in 0..size {
            v.push(self.deserialize_int::<T>()?);
        }
        Ok(v)
    }

    /// Shared size guard: `size > 50000000` is rejected.
    fn deserialize_len(&mut self) -> Result<usize> {
        let size: u32 = self.deserialize_int()?;
        self.check_len(size)?;
        Ok(size as usize)
    }

    /// u32 length prefix with the shared 50M sanity guard (public for the
    /// LSTM deserializers that need the count without an element read).
    pub fn deserialize_len_public(&mut self) -> Result<usize> {
        self.deserialize_len()
    }

    fn check_len(&self, size: u32) -> Result<()> {
        if size > 50_000_000 {
            Err(SerialError::BadLength)
        } else {
            Ok(())
        }
    }

    /// FGets for the text-format loaders (unicharset, params): read a line
    /// including '\n', at most buffer_size bytes; returns None at EOF.
    pub fn fgets(&mut self, buffer_size: usize) -> Option<Vec<u8>> {
        assert!(!self.is_writing, "fgets while writing");
        let mut line = Vec::with_capacity(32);
        while line.len() + 1 < buffer_size && self.offset < self.data.len() {
            let b = self.data[self.offset];
            self.offset += 1;
            line.push(b);
            if b == b'\n' {
                break;
            }
        }
        if line.is_empty() { None } else { Some(line) }
    }
}

/// Trait for fixed-size little-endian scalars used by the reader/writer.
pub trait IntBytes: Copy + Default {
    const BYTES: usize;
    fn to_le_bytes_array(&self) -> [u8; 8];
    fn from_le_bytes_array(b: &[u8; 8]) -> Self;
}

macro_rules! impl_int {
    ($ty:ty, $bytes:expr) => {
        impl IntBytes for $ty {
            const BYTES: usize = $bytes;
            fn to_le_bytes_array(&self) -> [u8; 8] {
                let raw = <$ty>::to_le_bytes(*self);
                let mut out = [0u8; 8];
                out[..$bytes].copy_from_slice(&raw);
                out
            }
            fn from_le_bytes_array(b: &[u8; 8]) -> Self {
                let mut raw = [0u8; $bytes];
                raw.copy_from_slice(&b[..$bytes]);
                <$ty>::from_le_bytes(raw)
            }
        }
    };
}

impl_int!(u8, 1);
impl_int!(i8, 1);
impl_int!(u16, 2);
impl_int!(i16, 2);
impl_int!(u32, 4);
impl_int!(i32, 4);
impl_int!(u64, 8);
impl_int!(i64, 8);

/// f64 LE (WeightMatrix int8 scales are stored as doubles).
impl IntBytes for f64 {
    const BYTES: usize = 8;
    fn to_le_bytes_array(&self) -> [u8; 8] {
        self.to_le_bytes()
    }
    fn from_le_bytes_array(b: &[u8; 8]) -> Self {
        f64::from_le_bytes(*b)
    }
}

/// f32 LE (used by the LSTM weight loaders later).
impl IntBytes for f32 {
    const BYTES: usize = 4;
    fn to_le_bytes_array(&self) -> [u8; 8] {
        let raw = self.to_le_bytes();
        let mut out = [0u8; 8];
        out[..4].copy_from_slice(&raw);
        out
    }
    fn from_le_bytes_array(b: &[u8; 8]) -> Self {
        let mut raw = [0u8; 4];
        raw.copy_from_slice(&b[..4]);
        f32::from_le_bytes(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_le_scalars() {
        let mut f = TFile::open_bytes(vec![1, 2, 3, 4]);
        let v: u32 = f.deserialize_int().unwrap();
        assert_eq!(v, 0x0403_0201);
    }

    #[test]
    fn swap_flips_multibyte_reads() {
        let mut f = TFile::open_bytes(vec![1, 2, 3, 4]);
        f.set_swap(true);
        let v: u32 = f.deserialize_int().unwrap();
        assert_eq!(v, 0x0102_0304);
    }

    #[test]
    fn string_roundtrip() {
        let mut w = TFile::default();
        w.open_write();
        w.serialize_string("hello");
        let bytes = w.close_write_bytes();
        let mut r = TFile::open_bytes(bytes);
        assert_eq!(r.deserialize_string().unwrap(), "hello");
    }

    #[test]
    fn eof_reports() {
        let mut f = TFile::open_bytes(vec![0, 1]);
        assert_eq!(
            f.deserialize_int::<u32>().err(),
            Some(SerialError::UnexpectedEof)
        );
    }

    #[test]
    fn bad_length_guard() {
        let mut f = TFile::open_bytes(vec![0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(f.deserialize_string().err(), Some(SerialError::BadLength));
    }

    #[test]
    fn pod_vec_matches_template() {
        // [4] u8 {10,20,30,40}
        let mut f = TFile::open_bytes(vec![4, 0, 0, 0, 10, 20, 30, 40]);
        assert_eq!(f.deserialize_pod_vec::<u8>().unwrap(), vec![10, 20, 30, 40]);
    }

    /// `TFile::FGets` (tfile.cpp:161): a line includes its newline, a bounded
    /// buffer truncates before the newline, and EOF returns `None`.
    #[test]
    fn fgets_stops_at_newline_and_eof() {
        let mut f = TFile::open_bytes(b"hello\nworld\nlast".to_vec());
        assert_eq!(f.fgets(1024), Some(b"hello\n".to_vec()));
        assert_eq!(f.fgets(1024), Some(b"world\n".to_vec()));
        assert_eq!(f.fgets(1024), Some(b"last".to_vec()));
        assert_eq!(f.fgets(1024), None);
        // `buffer_size - 1` bytes at most, without consuming the newline.
        let mut f = TFile::open_bytes(b"abcdefgh\nij".to_vec());
        assert_eq!(f.fgets(4), Some(b"abc".to_vec()));
        assert_eq!(f.fgets(4), Some(b"def".to_vec()));
        assert_eq!(f.fgets(4), Some(b"gh\n".to_vec()));
    }

    #[test]
    fn f_skips_overflow() {
        let mut f = TFile::open_bytes(vec![1, 2, 3]);
        assert!(!f.skip(4));
        assert_eq!(f.offset(), 3); // clamps to end like C++
    }
}
