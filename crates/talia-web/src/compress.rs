//! Response compression as Effect's middleware does it for upstream
//! (`http.ts:480-610`, `effect/http/internal/compression.ts`).

use std::io::Write as _;

/// Smaller bodies are sent as they are.
pub(crate) const MIN_SIZE: u64 = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Algorithm {
    Zstd,
    Brotli,
    Gzip,
    Deflate,
}

/// In upstream's order of preference.
const PREFERRED: [Algorithm; 4] = [
    Algorithm::Zstd,
    Algorithm::Brotli,
    Algorithm::Gzip,
    Algorithm::Deflate,
];

impl Algorithm {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Zstd => "zstd",
            Self::Brotli => "br",
            Self::Gzip => "gzip",
            Self::Deflate => "deflate",
        }
    }

    pub(crate) fn compress(self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        match self {
            Self::Zstd => zstd::stream::encode_all(data, 5),
            Self::Brotli => {
                let mut out = Vec::new();
                let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
                writer.write_all(data)?;
                writer.flush()?;
                drop(writer);
                Ok(out)
            }
            Self::Gzip => {
                let level = flate2::Compression::new(6);
                let mut encoder = flate2::write::GzEncoder::new(Vec::new(), level);
                encoder.write_all(data)?;
                encoder.finish()
            }
            Self::Deflate => {
                let level = flate2::Compression::default();
                let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), level);
                encoder.write_all(data)?;
                encoder.finish()
            }
        }
    }
}

pub(crate) fn compressible(content_type: &str) -> bool {
    let kind = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    kind.starts_with("text/")
        || matches!(
            kind.as_str(),
            "application/json"
                | "application/javascript"
                | "application/xml"
                | "image/svg+xml"
                | "application/wasm"
        )
        || kind.ends_with("+json")
        || kind.ends_with("+xml")
}

/// `q` of one `Accept-Encoding` member: `0(.ddd)?` or `1(.000)?`.
fn quality(text: &str) -> Option<bool> {
    let (whole, decimals) = text.split_once('.').unwrap_or((text, ""));
    if decimals.len() > 3 || !decimals.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match whole {
        "0" => Some(decimals.bytes().any(|b| b != b'0')),
        "1" if decimals.bytes().all(|b| b == b'0') => Some(true),
        _ => None,
    }
}

/// The algorithm for an `Accept-Encoding` header. One member that does not
/// parse makes the whole header count for nothing.
pub(crate) fn negotiate(header: &str) -> Option<Algorithm> {
    let mut accepted: Vec<(String, bool)> = Vec::new();
    for part in header.split(',') {
        let member = part.trim().to_ascii_lowercase();
        if member.is_empty() {
            continue;
        }
        let (token, wanted) = match member.split_once(';') {
            None => (member.as_str(), true),
            Some((token, rest)) => {
                let value = rest.trim_start_matches([' ', '\t']).strip_prefix("q=")?;
                (token.trim_end_matches([' ', '\t']), quality(value)?)
            }
        };
        let is_token = !token.is_empty()
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b));
        if !is_token {
            return None;
        }
        accepted.retain(|(name, _)| name != token);
        accepted.push((token.to_owned(), wanted));
    }
    let wanted = |name: &str| accepted.iter().find(|(n, _)| n == name).map(|(_, w)| *w);
    PREFERRED
        .into_iter()
        .find(|algorithm| wanted(algorithm.name()).or_else(|| wanted("*")) == Some(true))
}
