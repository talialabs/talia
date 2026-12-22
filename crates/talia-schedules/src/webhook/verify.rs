//! SECURITY: what stands between anyone and a task's run: the token in the URL,
//! and the sender's signature when the task asks for one
//! (`webhookVerification.ts`, `newWebhookToken`).

use base64::Engine as _;
use base64::alphabet::STANDARD;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use talia_contracts_rpc::{
    ScheduledTaskWebhookSignature, ScheduledTaskWebhookSignatureEncoding as Encoding,
};
use talia_prims::{Random, js};

/// A new token: 32 random bytes, as the URL carries them.
pub(crate) fn new_token(random: &dyn Random) -> String {
    let mut bytes = [0_u8; 32];
    random.fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Compares hashes, so the comparison does not tell either string's length.
pub(crate) fn matches(given: &str, held: &str) -> bool {
    Sha256::digest(given.as_bytes())
        .as_slice()
        .ct_eq(Sha256::digest(held.as_bytes()).as_slice())
        .into()
}

/// Whether `header` holds the HMAC-SHA256 of `body` under `secret`, written as
/// the task says.
pub(crate) fn signed(
    signature: &ScheduledTaskWebhookSignature,
    secret: &str,
    header: Option<&str>,
    body: &[u8],
) -> bool {
    let Some(header) = header else {
        return false;
    };
    let value = js::trim(header);
    let prefix = signature.prefix.as_str();
    if !prefix.is_empty() && !value.to_lowercase().starts_with(&prefix.to_lowercase()) {
        return false;
    }
    let after = i64::try_from(js::utf16_len(prefix)).unwrap_or(i64::MAX);
    let candidate = js::slice(value, after, None);
    let tag = match signature.encoding {
        Encoding::Hex => hex(&candidate),
        Encoding::Base64 => base64(&candidate),
    };
    let Some(tag) = tag else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&tag).is_ok()
}

fn hex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .chunks(2)
        .map(|pair| u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok())
        .collect()
}

/// Standard base64 with its padding; line breaks are passed over.
fn base64(text: &str) -> Option<Vec<u8>> {
    const DECODE: GeneralPurpose = GeneralPurpose::new(
        &STANDARD,
        GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    let stripped: String = text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    DECODE.decode(stripped).ok()
}
