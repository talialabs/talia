//! The text of a notice, sealed for one browser: RFC 8291 over the content
//! coding `aes128gcm` of RFC 8188. The push service in between reads nothing.

use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use p256::elliptic_curve::point::AffineCoordinates as _;
use p256::elliptic_curve::sec1::ToSec1Point as _;
use p256::{PublicKey, SecretKey};
use ring::aead::{AES_128_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hmac;
use talia_prims::Random;

/// An uncompressed point: 4, x and y.
const POINT: usize = 65;
const SECRET: usize = 16;
const SALT: usize = 16;
/// The size of a record, as the header says it. There is one record, and the
/// push services take 4096 bytes in all.
const RECORD: u32 = 4096;
/// The last record ends with it; padding would follow.
const LAST: u8 = 2;
/// What may be sealed: a body has 86 bytes before it, this byte and the 16 of
/// the tag behind it.
pub const LARGEST: usize = 4096 - 86 - 1 - 16;

/// The two keys of a push address, as the browser gave them. No `Debug`: with
/// the second, texts can be made that the page takes for this machine's.
#[derive(Clone)]
pub struct PhoneKeys {
    point: PublicKey,
    /// The text of `point`, which is part of what is hashed.
    p256dh: [u8; POINT],
    auth: [u8; SECRET],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    #[error("the text is too long for a notice")]
    TooLong,
    #[error("the text could not be sealed")]
    Failed,
}

/// Base64url, with or without the padding that some libraries add.
fn decoded<const N: usize>(text: &str) -> Option<[u8; N]> {
    // No text of the right length is longer, whatever it holds.
    if text.len() > N.div_ceil(3) * 4 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(text);
    let bytes = bytes.or_else(|_| URL_SAFE.decode(text)).ok()?;
    bytes.try_into().ok()
}

/// The public key of the account service in the one form that is compared and
/// sent, if it is a key.
#[must_use]
pub fn public_key(text: &str) -> Option<String> {
    let bytes: [u8; POINT] = decoded(text)?;
    is_point(&bytes)?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

fn is_point(bytes: &[u8; POINT]) -> Option<PublicKey> {
    // The other forms of a point are not what a browser gives.
    (bytes[0] == 4).then_some(())?;
    PublicKey::from_sec1_bytes(bytes).ok()
}

impl PhoneKeys {
    /// From `keys` of a `PushSubscription`. None for anything else.
    #[must_use]
    pub fn read(p256dh: &str, auth: &str) -> Option<Self> {
        let p256dh = decoded(p256dh)?;
        Some(Self {
            point: is_point(&p256dh)?,
            p256dh,
            auth: decoded(auth)?,
        })
    }

    /// Seals `text` with a key that is made for it and forgotten: the body of the
    /// request.
    ///
    /// # Errors
    /// When the text is longer than [`LARGEST`].
    pub fn seal(&self, text: &[u8], random: &dyn Random) -> Result<Vec<u8>, SealError> {
        let mut salt = [0; SALT];
        random.fill(&mut salt);
        self.seal_with(text, salt, &one_time_key(random)?)
    }

    fn seal_with(
        &self,
        text: &[u8],
        salt: [u8; SALT],
        own: &SecretKey,
    ) -> Result<Vec<u8>, SealError> {
        if text.len() > LARGEST {
            return Err(SealError::TooLong);
        }
        let shared = self.point.to_projective() * *own.to_nonzero_scalar();
        let shared = shared.to_affine().x();
        let point = own.public_key().to_sec1_point(false);
        let point = point.as_bytes();

        let info = [&b"WebPush: info\0"[..], &self.p256dh[..], point].concat();
        let secret: [u8; 32] = expand(&keyed(&self.auth, shared.as_ref()), &info);
        let root = keyed(&salt, &secret);
        let key: [u8; 16] = expand(&root, b"Content-Encoding: aes128gcm\0");
        let nonce: [u8; NONCE_LEN] = expand(&root, b"Content-Encoding: nonce\0");

        let mut body = Vec::with_capacity(4096);
        body.extend_from_slice(&salt);
        body.extend_from_slice(&RECORD.to_be_bytes());
        body.extend(u8::try_from(point.len()));
        body.extend_from_slice(point);
        let mut record = text.to_vec();
        record.push(LAST);
        let key = UnboundKey::new(&AES_128_GCM, &key).map_err(|_| SealError::Failed)?;
        LessSafeKey::new(key)
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut record,
            )
            .map_err(|_| SealError::Failed)?;
        body.extend_from_slice(&record);
        Ok(body)
    }
}

/// Bytes that are no key are as rare as finding one by guessing; so three tries
/// are more than enough, and a source that only gives zeros ends.
fn one_time_key(random: &dyn Random) -> Result<SecretKey, SealError> {
    for _ in 0..3 {
        let mut bytes = [0; 32];
        random.fill(&mut bytes);
        if let Ok(key) = SecretKey::from_slice(&bytes) {
            return Ok(key);
        }
    }
    Err(SealError::Failed)
}

/// HKDF-Extract (RFC 5869).
fn keyed(salt: &[u8], material: &[u8]) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, salt), material)
}

/// HKDF-Expand, for no more than one block.
fn expand<const N: usize>(root: &hmac::Tag, info: &[u8]) -> [u8; N] {
    const { assert!(N <= 32) };
    let block = keyed(root.as_ref(), &[info, &[1]].concat());
    let mut out = [0; N];
    out.copy_from_slice(&block.as_ref()[..N]);
    out
}

#[cfg(test)]
mod tests {
    use talia_prims::SeededRandom;

    use super::*;

    // RFC 8291, section 5 and appendix A.
    const TEXT: &str = "When I grow up, I want to be a watermelon";
    const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";
    const PHONE: &str =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    const PHONE_SECRET: &str = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";
    const OWN_SECRET: &str = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
    const THE_SALT: &str = "DGv6ra1nlYgDCS1FRnbzlw";
    const BODY: &str = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";

    #[test]
    fn a_text_is_sealed_as_the_rfc_seals_it() {
        let keys = PhoneKeys::read(PHONE, AUTH).unwrap();
        let own: [u8; 32] = decoded(OWN_SECRET).unwrap();
        let own = SecretKey::from_slice(&own).unwrap();
        let salt = decoded(THE_SALT).unwrap();
        let body = keys.seal_with(TEXT.as_bytes(), salt, &own).unwrap();
        assert_eq!(URL_SAFE_NO_PAD.encode(body), BODY);
    }

    /// As the browser does it.
    fn opened(body: &[u8]) -> Vec<u8> {
        let secret: [u8; 32] = decoded(PHONE_SECRET).unwrap();
        let secret = SecretKey::from_slice(&secret).unwrap();
        let (salt, rest) = body.split_at(SALT);
        assert_eq!(rest[..5], [0, 0, 16, 0, 65]);
        let (point, record) = rest[5..].split_at(POINT);
        let sender = PublicKey::from_sec1_bytes(point).unwrap();
        let shared = sender.to_projective() * *secret.to_nonzero_scalar();
        let shared = shared.to_affine().x();
        let phone: [u8; POINT] = decoded(PHONE).unwrap();
        let info = [&b"WebPush: info\0"[..], &phone[..], point].concat();
        let auth: [u8; SECRET] = decoded(AUTH).unwrap();
        let secret: [u8; 32] = expand(&keyed(&auth, shared.as_ref()), &info);
        let root = keyed(salt, &secret);
        let key: [u8; 16] = expand(&root, b"Content-Encoding: aes128gcm\0");
        let nonce: [u8; NONCE_LEN] = expand(&root, b"Content-Encoding: nonce\0");
        let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key).unwrap());
        let mut record = record.to_vec();
        let nonce = Nonce::assume_unique_for_key(nonce);
        let text = key.open_in_place(nonce, Aad::empty(), &mut record).unwrap();
        let (last, text) = text.split_last().unwrap();
        assert_eq!(*last, LAST);
        text.to_vec()
    }

    #[test]
    fn each_text_has_a_key_and_a_salt_of_its_own() {
        let keys = PhoneKeys::read(PHONE, AUTH).unwrap();
        let random = SeededRandom::from_number(1);
        let long = vec![b'x'; LARGEST];
        for text in [TEXT.as_bytes(), b"", &long] {
            let (one, two) = (
                keys.seal(text, &random).unwrap(),
                keys.seal(text, &random).unwrap(),
            );
            assert_ne!(one[..SALT], two[..SALT]);
            assert_ne!(one[SALT + 5..][..POINT], two[SALT + 5..][..POINT]);
            assert!(one.len() <= 4096);
            assert_eq!((opened(&one), opened(&two)), (text.to_vec(), text.to_vec()));
        }
        let too_long = vec![b'x'; LARGEST + 1];
        assert_eq!(keys.seal(&too_long, &random), Err(SealError::TooLong));
    }

    #[test]
    fn only_a_point_and_sixteen_bytes_are_keys() {
        // With padding, as some write it.
        assert!(PhoneKeys::read(&format!("{PHONE}="), &format!("{AUTH}==")).is_some());
        let off = PHONE.replacen("BCVx", "BCVy", 1);
        let compressed = URL_SAFE_NO_PAD.encode([2; 33]);
        let hybrid = PHONE.replacen("BCVx", "BiVx", 1);
        for wrong in [
            "",
            "x",
            PHONE_SECRET,
            &off,
            &compressed,
            &hybrid,
            &PHONE[1..],
        ] {
            assert!(PhoneKeys::read(wrong, AUTH).is_none(), "{wrong}");
            assert_eq!(public_key(wrong), None, "{wrong}");
        }
        for wrong in ["", "x", PHONE, &AUTH[..20], "!!!!!!!!!!!!!!!!!!!!!!"] {
            assert!(PhoneKeys::read(PHONE, wrong).is_none(), "{wrong}");
        }
        assert_eq!(public_key(&format!("{PHONE}=")).as_deref(), Some(PHONE));
    }
}
