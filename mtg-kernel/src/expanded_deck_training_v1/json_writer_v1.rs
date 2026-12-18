//! Compact JSON for training records. Trajectories contain long arrays of
//! integer indices and binary32 bit patterns. Single digits can be emitted
//! directly, and short writes can use constant-length copies.
//!
//! [`CompactFastIntegersV1`] writes the ASCII digits 0 through 9 and delegates
//! other values of those integer types to [`CompactFormatter`]. All other
//! methods use the same `Formatter` defaults as the compact formatter.
//! [`VecSinkV1`] uses `extend_from_slice` once per write, preserving the
//! vector growth policy that determines the record cache charge.
//!
//! These records use derived serializers or delegate to serializer methods,
//! including the borrowed checkpoint tensors' `collect_seq` over raw bits.
//! A custom implementation inspecting the serializer's concrete type could
//! distinguish this writer from `serde_json::to_writer`.

use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter};
use std::io;

/// Append a compact document to an existing buffer.
pub(super) fn to_vec_into_v1<T: ?Sized + Serialize>(
    bytes: &mut Vec<u8>,
    value: &T,
) -> serde_json::Result<()> {
    let mut serializer =
        serde_json::Serializer::with_formatter(VecSinkV1(bytes), CompactFastIntegersV1);
    value.serialize(&mut serializer)
}

/// `serde_json`'s compact formatter, with one-digit integers written
/// directly. See the module documentation.
#[derive(Clone, Copy, Debug, Default)]
struct CompactFastIntegersV1;

macro_rules! one_digit_unsigned_v1 {
    ($($method:ident: $ty:ty),* $(,)?) => {$(
        #[inline]
        fn $method<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: $ty) -> io::Result<()> {
            if value < 10 {
                writer.write_all(&[b'0' + value as u8])
            } else {
                CompactFormatter.$method(writer, value)
            }
        }
    )*};
}

macro_rules! one_digit_signed_v1 {
    ($($method:ident: $ty:ty),* $(,)?) => {$(
        #[inline]
        fn $method<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: $ty) -> io::Result<()> {
            if (0..10).contains(&value) {
                writer.write_all(&[b'0' + value as u8])
            } else {
                CompactFormatter.$method(writer, value)
            }
        }
    )*};
}

impl Formatter for CompactFastIntegersV1 {
    one_digit_unsigned_v1!(write_u8: u8, write_u16: u16, write_u32: u32, write_u64: u64);
    one_digit_signed_v1!(write_i8: i8, write_i16: i16, write_i32: i32, write_i64: i64);
}

/// Appends to a `Vec<u8>` with the result of `impl Write for Vec<u8>`.
struct VecSinkV1<'a>(&'a mut Vec<u8>);

impl io::Write for VecSinkV1<'_> {
    #[inline]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        append_v1(self.0, bytes);
        Ok(bytes.len())
    }

    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        append_v1(self.0, bytes);
        Ok(())
    }

    /// `Vec<u8>`'s own (serde_json does not call it).
    fn write_vectored(&mut self, bytes: &[io::IoSlice<'_>]) -> io::Result<usize> {
        io::Write::write_vectored(&mut *self.0, bytes)
    }

    #[inline]
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Each short arm gives the compiler a constant copy length. All arms
/// use the same reservation behavior as `Vec::extend_from_slice`.
#[inline(always)]
fn append_v1(out: &mut Vec<u8>, bytes: &[u8]) {
    macro_rules! fixed_lengths_v1 {
        ($($n:literal)*) => {
            match bytes.len() {
                $($n => {
                    let fixed: &[u8; $n] = bytes.try_into().expect("the arm's length");
                    out.extend_from_slice(fixed)
                })*
                _ => out.extend_from_slice(bytes),
            }
        };
    }
    fixed_lengths_v1!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16)
}

#[cfg(test)]
mod tests;
