//! What a password is enciphered with on its way from the keyring, as libsecret does it: the Secret
//! Service's `dh-ietf1024-sha256-aes128-cbc-pkcs7`. Both sides find the same key, and who only
//! listens on the bus does not.

use aes::Aes128;
use cbc::Decryptor;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut as _, KeyIvInit as _};
use num_bigint::BigUint;
use ring::rand::{SecureRandom as _, SystemRandom};

pub(in crate::browser_import) const ALGORITHM: &str = "dh-ietf1024-sha256-aes128-cbc-pkcs7";
const SIZE: usize = 128;
/// The second group of RFC 2409, whose generator is 2.
const PRIME: &[u8] =
    b"FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22\
    514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6\
    F44C42E9A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE649286651ECE65381\
    FFFFFFFFFFFFFFFF";

fn prime() -> BigUint {
    BigUint::parse_bytes(PRIME, 16).unwrap_or_default()
}

fn whole(number: &BigUint) -> [u8; SIZE] {
    let bytes = number.to_bytes_be();
    let mut all = [0; SIZE];
    all[SIZE.saturating_sub(bytes.len())..].copy_from_slice(&bytes);
    all
}

/// Our half, for one session.
pub(in crate::browser_import) struct Half(BigUint);

impl Half {
    pub(in crate::browser_import) fn new() -> Option<Self> {
        let mut bytes = [0; SIZE];
        SystemRandom::new().fill(&mut bytes).ok()?;
        Some(Self::of(&bytes))
    }

    fn of(bytes: &[u8]) -> Self {
        Self(BigUint::from_bytes_be(bytes))
    }

    /// What the other side is told.
    pub(in crate::browser_import) fn public(&self) -> [u8; SIZE] {
        whole(&BigUint::from(2_u8).modpow(&self.0, &prime()))
    }

    /// The key, from what the other side has told. None for a number that would make it known.
    pub(in crate::browser_import) fn key(&self, theirs: &[u8]) -> Option<Key> {
        let (one, prime) = (BigUint::from(1_u8), prime());
        let theirs = BigUint::from_bytes_be(theirs);
        if theirs <= one || theirs >= &prime - &one {
            return None;
        }
        let shared = whole(&theirs.modpow(&self.0, &prime));
        let from = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, &[]).extract(&shared);
        let mut key = [0; 32];
        // The first half of a whole block is what a shorter one is.
        let made = from.expand(&[], ring::hkdf::HKDF_SHA256).ok()?;
        made.fill(&mut key).ok()?;
        key.first_chunk().copied().map(Key)
    }
}

pub(in crate::browser_import) struct Key(pub(in crate::browser_import) [u8; 16]);

impl Key {
    pub(super) fn open(&self, iv: &[u8], secret: &[u8]) -> Option<Vec<u8>> {
        let cipher = Decryptor::<Aes128>::new_from_slices(&self.0, iv).ok()?;
        cipher.decrypt_padded_vec_mut::<Pkcs7>(secret).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python made these from the same two numbers with its own `pow`, `hmac` and openssl.
    #[test]
    fn the_key_is_the_one_that_others_find() {
        let theirs = "8233e7f47db2d5a995c478b5602e68afc0973d7e5c2b6d51dc5dd8c054e2d66d6ae1165f0b28ea00\
            d22712dbeaf69636ec4457522e87203bd82d7a13de3c18bb8d331e66ced1e98b8cd70af623af250e\
            efbd620aa647c3a66e5881965c07657900caa6b62edacb5f0de50f8e5b707fabbec581231d6da261\
            9972592c5ee9d47c";
        let secret = "906adbc8e56b45056a76d3301ca626fd";
        let bytes = |hex: &str| -> Vec<u8> {
            let byte = |at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
            (0..hex.len()).step_by(2).map(byte).collect()
        };
        let ours: Vec<u8> = (1..=128).collect();
        let key = Half::of(&ours).key(&bytes(theirs)).unwrap();
        assert_eq!(key.open(&[7; 16], &bytes(secret)).unwrap(), b"made-up");
        assert!(key.open(&[7; 15], &bytes(secret)).is_none());
        assert!(Half::of(&ours).key(&[1]).is_none());
    }
}
