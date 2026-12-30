//! What `CompressionStream` and `DecompressionStream` do to their bytes.

use std::io::Read;

use flate2::Compression;
use flate2::read::{
    DeflateDecoder, DeflateEncoder, GzEncoder, MultiGzDecoder, ZlibDecoder, ZlibEncoder,
};

/// The most a stream may unpack to, as a small one can hold very much.
const LIMIT: u64 = 256 << 20;

/// `None` for a format there is not, and for data not in it.
pub(crate) fn run(data: &[u8], format: &str, pack: bool) -> Option<Vec<u8>> {
    let level = Compression::default();
    let mut reader: Box<dyn Read + '_> = match (format, pack) {
        ("gzip", true) => Box::new(GzEncoder::new(data, level)),
        ("gzip", false) => Box::new(MultiGzDecoder::new(data)),
        ("deflate", true) => Box::new(ZlibEncoder::new(data, level)),
        ("deflate", false) => Box::new(ZlibDecoder::new(data)),
        ("deflate-raw", true) => Box::new(DeflateEncoder::new(data, level)),
        ("deflate-raw", false) => Box::new(DeflateDecoder::new(data)),
        _ => return None,
    };
    let mut out = Vec::new();
    let read = reader.by_ref().take(LIMIT + 1).read_to_end(&mut out).ok()?;
    (read as u64 <= LIMIT).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::run;

    #[test]
    fn each_format_comes_back_as_it_went() {
        for format in ["gzip", "deflate", "deflate-raw"] {
            let packed = run(b"abcabcabc", format, true).unwrap();
            assert_eq!(run(&packed, format, false).unwrap(), b"abcabcabc");
        }
        assert_eq!(run(b"not packed", "gzip", false), None);
        assert_eq!(run(b"", "brotli", true), None);
    }
}
