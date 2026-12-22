//! Signatures with a key of this server (`auth/PayloadSigner.ts`): those of
//! upload and asset URLs (`assets/AssetSigner.ts`), and of guest links.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use talia_app::{Need, ServerOptions};
use talia_prims::Random;
use tokio::sync::OnceCell;

pub(crate) const ASSET_KEY: &str = "asset-access-signing-key";

/// HMAC-SHA256 with a key of its own, made at the first use and kept in
/// `<state>/secrets/<name>.bin`.
pub struct Signer {
    name: &'static str,
    options: Need<ServerOptions>,
    random: Arc<dyn Random>,
    key: OnceCell<Vec<u8>>,
}

/// Creates `dir/name` with `content` unless it exists, and returns what the
/// file holds: whoever links first wins, and nobody sees half a file.
pub(crate) async fn read_or_create(
    path: &Path,
    content: Vec<u8>,
    private: bool,
) -> io::Result<Vec<u8>> {
    match tokio::fs::read(path).await {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        other => return other,
    }
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        use std::io::Write as _;
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        let parent = path.parent().ok_or(io::ErrorKind::NotFound)?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(if private { 0o700 } else { 0o755 })
            .create(parent)?;
        // Unique without saying anything about what is written.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_extension(format!("{}-{number}.tmp", std::process::id()));
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if private { 0o600 } else { 0o644 })
            .open(&temporary)
            .and_then(|mut file| {
                file.write_all(&content)?;
                file.sync_all()
            })
            .and_then(|()| match std::fs::hard_link(&temporary, &path) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
                _ => Ok(()),
            });
        let _ = std::fs::remove_file(&temporary);
        written?;
        std::fs::read(&path)
    })
    .await
    .map_err(io::Error::other)?
}

impl Signer {
    #[must_use]
    pub fn new(name: &'static str, options: Need<ServerOptions>, random: Arc<dyn Random>) -> Self {
        Self {
            name,
            options,
            random,
            key: OnceCell::new(),
        }
    }

    async fn mac(&self, payload: &str) -> io::Result<Hmac<Sha256>> {
        let key = self
            .key
            .get_or_try_init(|| async {
                let mut drawn = vec![0; 32];
                self.random.fill(&mut drawn);
                let secrets = self.options.get().state_dir.join("secrets");
                let path = secrets.join(format!("{}.bin", self.name));
                let key = read_or_create(&path, drawn, true).await?;
                if key.is_empty() {
                    return Err(io::Error::other("the signing key file is empty"));
                }
                Ok(key)
            })
            .await?;
        let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(io::Error::other)?;
        mac.update(payload.as_bytes());
        Ok(mac)
    }

    /// `payload.signature`, the payload being `claims` in base64url.
    ///
    /// # Errors
    ///
    /// The key cannot be read or made.
    pub async fn token(&self, claims: &[u8]) -> io::Result<String> {
        let payload = URL_SAFE_NO_PAD.encode(claims);
        let signature = self.sign(&payload).await?;
        Ok(format!("{payload}.{signature}"))
    }

    /// The signature of `text` alone, in base64url.
    pub(crate) async fn sign(&self, text: &str) -> io::Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(self.mac(text).await?.finalize().into_bytes()))
    }

    /// The first `length` bytes of the signature of `text`, in base64url.
    ///
    /// # Errors
    ///
    /// The key cannot be read or made.
    pub async fn sign_short(&self, text: &str, length: usize) -> io::Result<String> {
        let whole = self.mac(text).await?.finalize().into_bytes();
        Ok(URL_SAFE_NO_PAD.encode(&whole[..length.min(whole.len())]))
    }

    /// Whether [`Signer::sign_short`] made `signature`.
    pub async fn verify_short(&self, text: &str, length: usize, signature: &str) -> bool {
        let Ok(signature) = URL_SAFE_NO_PAD.decode(signature) else {
            return false;
        };
        let mac = match self.mac(text).await {
            Ok(mac) => mac,
            Err(error) => {
                tracing::error!(%error, key = self.name, "could not load a signing key");
                return false;
            }
        };
        // Compared in constant time.
        signature.len() == length && mac.verify_truncated_left(&signature).is_ok()
    }

    /// The claims of a payload with a good signature.
    pub async fn open(&self, payload: &str, signature: &str) -> Option<Vec<u8>> {
        // Decoding rejects a signature that is not in canonical base64url.
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        let mac = match self.mac(payload).await {
            Ok(mac) => mac,
            Err(error) => {
                tracing::error!(%error, key = self.name, "could not load a signing key");
                return None;
            }
        };
        mac.verify_slice(&signature).ok()?;
        URL_SAFE_NO_PAD.decode(payload).ok()
    }
}
