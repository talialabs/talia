//! The key that signs upload and asset URLs (`assets/AssetSigner.ts`,
//! `auth/PayloadSigner.ts`).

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

const KEY_FILE: &str = "asset-access-signing-key.bin";

pub(crate) struct Signer {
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
    pub(crate) fn new(options: Need<ServerOptions>, random: Arc<dyn Random>) -> Self {
        Self {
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
                let path = self.options.get().state_dir.join("secrets").join(KEY_FILE);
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
    pub(crate) async fn token(&self, claims: &[u8]) -> io::Result<String> {
        let payload = URL_SAFE_NO_PAD.encode(claims);
        let signature = self.sign(&payload).await?;
        Ok(format!("{payload}.{signature}"))
    }

    /// The signature of `text` alone, in base64url.
    pub(crate) async fn sign(&self, text: &str) -> io::Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(self.mac(text).await?.finalize().into_bytes()))
    }

    /// The claims of a payload with a good signature.
    pub(crate) async fn open(&self, payload: &str, signature: &str) -> Option<Vec<u8>> {
        // Decoding rejects a signature that is not in canonical base64url.
        let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
        let mac = match self.mac(payload).await {
            Ok(mac) => mac,
            Err(error) => {
                tracing::error!(%error, "could not load the asset signing key");
                return None;
            }
        };
        mac.verify_slice(&signature).ok()?;
        URL_SAFE_NO_PAD.decode(payload).ok()
    }
}
