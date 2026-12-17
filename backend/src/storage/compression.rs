//! Transparent zstd compression for snapshot bodies and change diffs (#168).
//!
//! Decompression always enforces a strict upper bound on output size, checking
//! both any frame-declared content size and the actual bytes produced, so a
//! corrupted or hostile compressed payload cannot exhaust memory.

use std::io::Read;

/// Payloads shorter than this rarely shrink once a zstd frame header is added.
pub const MIN_COMPRESS_BYTES: usize = 64;
/// Default zstd compression level (good ratio, low CPU).
pub const ZSTD_LEVEL: i32 = 3;
/// Default hard ceiling on decompressed payload size (32 MiB).
pub const DEFAULT_MAX_DECOMPRESSED_BYTES: usize = 32 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Plain,
    Zstd,
}

impl Encoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Encoding::Plain => "plain",
            Encoding::Zstd => "zstd",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, CompressionError> {
        match raw {
            "plain" => Ok(Encoding::Plain),
            "zstd" => Ok(Encoding::Zstd),
            other => Err(CompressionError::UnknownEncoding(other.to_owned())),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CompressionError {
    #[error("unknown storage encoding {0:?}")]
    UnknownEncoding(String),
    #[error("zstd compression failed: {0}")]
    Compress(std::io::Error),
    #[error("zstd decompression failed: {0}")]
    Decompress(std::io::Error),
    #[error("decompressed payload exceeds limit of {limit} bytes")]
    DecompressionLimitExceeded { limit: usize },
    #[error("decompressed payload is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
}

/// Compress `input` with zstd.
pub fn compress_bytes(input: &[u8]) -> Result<Vec<u8>, CompressionError> {
    zstd::bulk::compress(input, ZSTD_LEVEL).map_err(CompressionError::Compress)
}

/// Compress `text` only when it is at least [`MIN_COMPRESS_BYTES`] and the
/// compressed frame is strictly smaller than the UTF-8 input.
pub fn compress_if_smaller(text: &str) -> Result<Option<Vec<u8>>, CompressionError> {
    let raw = text.as_bytes();
    if raw.len() < MIN_COMPRESS_BYTES {
        return Ok(None);
    }
    let compressed = compress_bytes(raw)?;
    if compressed.len() < raw.len() {
        Ok(Some(compressed))
    } else {
        Ok(None)
    }
}

/// Decompress a zstd frame while strictly enforcing `max_bytes`.
///
/// Rejects frames whose header declares a size above `max_bytes` before
/// allocating, and also caps actual decompressed bytes via a streaming reader
/// so frames with omitted or forged content sizes still stop at `max_bytes`.
pub fn decompress_limited(input: &[u8], max_bytes: usize) -> Result<Vec<u8>, CompressionError> {
    // Reject upfront if the frame header declares a content size above the cap.
    if let Ok(Some(declared)) = zstd::zstd_safe::get_frame_content_size(input)
        && declared > max_bytes as u64
    {
        return Err(CompressionError::DecompressionLimitExceeded { limit: max_bytes });
    }

    let decoder = zstd::stream::read::Decoder::new(input).map_err(CompressionError::Decompress)?;
    let mut limited = decoder.take((max_bytes as u64).saturating_add(1));
    let mut out = Vec::new();
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        let n = limited
            .read(&mut chunk)
            .map_err(CompressionError::Decompress)?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > max_bytes {
            return Err(CompressionError::DecompressionLimitExceeded { limit: max_bytes });
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Ok(out)
}

/// Decompress a zstd frame as UTF-8 text while strictly enforcing `max_bytes`.
pub fn decompress_string_limited(
    input: &[u8],
    max_bytes: usize,
) -> Result<String, CompressionError> {
    let bytes = decompress_limited(input, max_bytes)?;
    Ok(String::from_utf8(bytes)?)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn round_trip_html_and_diff() {
        let sample = "<html><body><h1>Lookout</h1><p>".to_owned()
            + &"repeated content for compression test\n".repeat(200)
            + "</p></body></html>";
        let compressed = compress_if_smaller(&sample)
            .unwrap()
            .expect("should shrink");
        assert!(
            compressed.len() < sample.len() / 5,
            "expected strong compression: {} vs {}",
            compressed.len(),
            sample.len()
        );
        let decoded = decompress_string_limited(&compressed, sample.len() + 16).unwrap();
        assert_eq!(decoded, sample);
    }

    #[test]
    fn tiny_inputs_stay_plain() {
        assert!(compress_if_smaller("body").unwrap().is_none());
        assert!(compress_if_smaller("").unwrap().is_none());
        assert!(
            compress_if_smaller("short text under 64 bytes")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn decompression_bomb_with_declared_size_is_rejected() {
        // 4 MiB of zeros compresses to < 200 bytes.
        let bomb = compress_bytes(&vec![0u8; 4 * 1024 * 1024]).unwrap();
        assert!(bomb.len() < 1024, "unexpected bomb size {}", bomb.len());
        let err = decompress_limited(&bomb, 64 * 1024).unwrap_err();
        assert!(matches!(
            err,
            CompressionError::DecompressionLimitExceeded { limit: 65536 }
        ));
    }

    #[test]
    fn decompression_bomb_without_declared_size_is_rejected_while_streaming() {
        // Streaming encoder does not write a frame content size header.
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), ZSTD_LEVEL).unwrap();
        let zeros = vec![b'A'; 64 * 1024];
        for _ in 0..32 {
            encoder.write_all(&zeros).unwrap();
        }
        let bomb = encoder.finish().unwrap();
        assert!(
            matches!(zstd::zstd_safe::get_frame_content_size(&bomb), Ok(None)),
            "stream frame should omit declared size"
        );
        let err = decompress_limited(&bomb, 128 * 1024).unwrap_err();
        assert!(matches!(
            err,
            CompressionError::DecompressionLimitExceeded { limit: 131072 }
        ));
    }

    #[test]
    fn exact_limit_is_allowed_and_one_byte_over_fails() {
        let payload = "x".repeat(1024);
        let compressed = compress_bytes(payload.as_bytes()).unwrap();
        assert_eq!(
            decompress_string_limited(&compressed, 1024).unwrap(),
            payload
        );
        assert!(matches!(
            decompress_limited(&compressed, 1023),
            Err(CompressionError::DecompressionLimitExceeded { limit: 1023 })
        ));
    }

    #[test]
    fn corrupt_and_non_utf8_payloads_return_errors() {
        assert!(matches!(
            decompress_limited(b"not a zstd frame", 1024),
            Err(CompressionError::Decompress(_))
        ));
        let non_utf8 = compress_bytes(&[0xff, 0xfe, 0xfd]).unwrap();
        assert!(matches!(
            decompress_string_limited(&non_utf8, 1024),
            Err(CompressionError::InvalidUtf8(_))
        ));
    }
}
