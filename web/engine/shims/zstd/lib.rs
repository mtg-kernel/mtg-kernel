//! Stand-in for `zstd` 0.11.2 covering exactly the API mtg-kernel calls.
//! The kernel uses zstd only to seal and open compressed record files, which a
//! demo game never touches. Every operation fails loudly instead of silently.
use std::io;

fn unavailable() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "zstd is not available in this build")
}

pub mod bulk {
    use super::{stream::raw::CParameter, unavailable};
    use std::io;

    pub struct Compressor;

    impl Compressor {
        pub fn new(_level: i32) -> io::Result<Self> {
            Err(unavailable())
        }

        pub fn set_parameter(&mut self, _parameter: CParameter) -> io::Result<()> {
            Err(unavailable())
        }

        pub fn compress(&mut self, _data: &[u8]) -> io::Result<Vec<u8>> {
            Err(unavailable())
        }
    }

    pub struct Decompressor;

    pub fn decompress_to_buffer(_data: &[u8], _out: &mut [u8]) -> io::Result<usize> {
        Err(unavailable())
    }

    impl Decompressor {
        pub fn upper_bound(_data: &[u8]) -> Option<usize> {
            None
        }

        pub fn new() -> io::Result<Self> {
            Err(unavailable())
        }

        pub fn decompress(&mut self, _data: &[u8], _capacity: usize) -> io::Result<Vec<u8>> {
            Err(unavailable())
        }
    }

    pub fn compress(_data: &[u8], _level: i32) -> io::Result<Vec<u8>> {
        Err(unavailable())
    }

    pub fn decompress(_data: &[u8], _capacity: usize) -> io::Result<Vec<u8>> {
        Err(unavailable())
    }
}

pub mod stream {
    use super::unavailable;
    use std::io::{self, Write};

    pub mod raw {
        #[derive(Clone, Copy, Debug)]
        pub enum CParameter {
            ChecksumFlag(bool),
            ContentSizeFlag(bool),
        }
    }

    pub struct Encoder<W: Write>(W);

    impl<W: Write> Encoder<W> {
        pub fn new(_writer: W, _level: i32) -> io::Result<Self> {
            Err(unavailable())
        }
    }
}

pub mod zstd_safe {
    /// As in zstd-safe 5.0: the sentinel values of `get_frame_content_size`.
    pub const CONTENTSIZE_UNKNOWN: u64 = u64::MAX;
    pub const CONTENTSIZE_ERROR: u64 = u64::MAX - 1;

    pub type ErrorCode = usize;
    pub type SafeResult = Result<usize, ErrorCode>;

    pub fn get_frame_content_size(_src: &[u8]) -> u64 {
        CONTENTSIZE_ERROR
    }

    pub fn find_frame_compressed_size(_src: &[u8]) -> SafeResult {
        Err(1)
    }
}
