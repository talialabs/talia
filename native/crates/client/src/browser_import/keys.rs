//! `ChromiumKeys.ts`: what a Chromium enciphers its cookies with. The password is in the Keychain or
//! in the keyring, and the system asks the person before it gives it out.

use std::num::NonZeroU32;

use ring::pbkdf2;

use super::Reason;

/// A browser's password. It does not show itself.
pub struct Secret(pub(super) String);

impl Secret {
    /// None for an empty one, which is as good as none.
    #[must_use]
    pub fn new(secret: String) -> Option<Self> {
        (!secret.is_empty()).then_some(Self(secret))
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Where the system keeps the passwords. Both wait for the person to answer the system's question.
pub trait Secrets: Send + Sync {
    /// The login Keychain of a Mac.
    fn keychain(&self, service: &str, account: &str) -> Result<Secret, Reason>;
    /// The Secret Service of a Linux desktop.
    fn keyring(&self, application: &str) -> Result<Secret, Reason>;
}

/// The real ones.
#[derive(Clone, Copy, Debug)]
pub(super) struct OfTheSystem;

impl Secrets for OfTheSystem {
    /// In the app's own process, so that the system's question names talia and what the person allows
    /// is allowed to talia alone.
    #[cfg(target_os = "macos")]
    fn keychain(&self, service: &str, account: &str) -> Result<Secret, Reason> {
        /// `errSecItemNotFound`.
        const NOT_FOUND: i32 = -25_300;
        let found = security_framework::passwords::get_generic_password(service, account);
        let bytes = found.map_err(|error| match error.code() {
            NOT_FOUND => Reason::KeychainItemMissing,
            _ => Reason::NeedsKeychainApproval,
        })?;
        let secret = String::from_utf8(bytes).map_err(|_| Reason::NeedsKeychainApproval)?;
        Secret::new(secret).ok_or(Reason::KeychainItemMissing)
    }

    #[cfg(not(target_os = "macos"))]
    fn keychain(&self, _service: &str, _account: &str) -> Result<Secret, Reason> {
        Err(Reason::UnsupportedPlatform)
    }

    #[cfg(target_os = "macos")]
    fn keyring(&self, _application: &str) -> Result<Secret, Reason> {
        Err(Reason::UnsupportedPlatform)
    }

    #[cfg(not(target_os = "macos"))]
    fn keyring(&self, application: &str) -> Result<Secret, Reason> {
        super::keyring::secret(application)
    }
}

/// What a cookie's value is enciphered with.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Key([u8; 16]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

impl Key {
    fn derived(password: &str, rounds: NonZeroU32) -> Self {
        let mut key = [0; 16];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA1,
            rounds,
            b"saltysalt",
            password.as_bytes(),
            &mut key,
        );
        Self(key)
    }

    pub(super) fn bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// `ChromiumKeyMaterial`.
#[derive(Debug)]
pub(super) struct Keys {
    pub(super) v10: Key,
    /// Linux alone: the keyring's, or why it gave none.
    pub(super) v11: Option<Result<Key, Reason>>,
    pub(super) empty: Option<Key>,
}

const MAC_ROUNDS: NonZeroU32 = NonZeroU32::new(1003).unwrap();
const LINUX_ROUNDS: NonZeroU32 = NonZeroU32::MIN;

impl Keys {
    pub(super) fn of_mac(secret: &Secret) -> Self {
        Self {
            v10: Key::derived(&secret.0, MAC_ROUNDS),
            v11: None,
            empty: None,
        }
    }

    /// Without a keyring, or without the browser's password in it, there can still be cookies that
    /// need neither. A no of the person's ends it.
    pub(super) fn of_linux(secret: Option<Result<Secret, Reason>>) -> Result<Self, Reason> {
        if let Some(Err(Reason::NeedsKeychainApproval)) = secret {
            return Err(Reason::NeedsKeychainApproval);
        }
        Ok(Self {
            // Chromium's own password where there is no keyring.
            v10: Key::derived("peanuts", LINUX_ROUNDS),
            v11: secret.map(|secret| secret.map(|secret| Key::derived(&secret.0, LINUX_ROUNDS))),
            empty: Some(Key::derived("", LINUX_ROUNDS)),
        })
    }
}
