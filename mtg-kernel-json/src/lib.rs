//! Share serde_json's byte reader across text and byte entry points. This
//! avoids generating two deserializers for each large kernel type.

pub use serde_json::*;

/// Deserialize JSON text, borrowing directly from the input when possible.
///
/// In serde_json 1.0.150 both entry points use `de::from_trait` (including
/// the final `end` check). StrRead delegates to SliceRead on these same
/// bytes. It skips a redundant UTF-8 check on parsed strings because the
/// input is UTF-8 and both readers validate escapes in `parse_str_bytes`.
#[inline]
pub fn from_str<'a, T: serde::Deserialize<'a>>(s: &'a str) -> Result<T> {
    serde_json::from_slice(s.as_bytes())
}
