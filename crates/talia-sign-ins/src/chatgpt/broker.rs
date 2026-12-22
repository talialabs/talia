//! Where the command of [`token`](super::token) asks for tokens: a socket in a
//! folder that only the user can enter (`CodexManagedTokenBroker.ts`).
//!
//! Whoever asks says for which server, instance and sign-in. If anything is
//! wrong with that, the connection ends without a word.

use std::fs::{DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use talia_kernel::Env;
use talia_model::ProviderInstanceId;
use talia_prims::Random;
use talia_prims::clock::timeout;
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::token::{Answer, COMMAND_TIMEOUT, MOST_ANSWERED, MOST_ASKED, Request, line, read};
use crate::hex;

/// The token of an instance's account, if it is still signed in as `key` says.
pub type Access =
    Arc<dyn Fn(ProviderInstanceId, String) -> BoxFuture<'static, Option<String>> + Send + Sync>;

const MAX_CONNECTIONS: usize = 32;
/// Requests that wait for a token.
const MAX_WAITING: usize = 16;
/// For a request to come, and for an answer to be taken.
const IDLE: Duration = Duration::from_secs(5);
/// Between two tries when no connection can be taken.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);
/// The systems allow 104 and 108, with a zero at the end.
const LONGEST_PATH: usize = 100;

/// The folder with the socket. Both go when this does.
struct Place {
    folder: PathBuf,
    /// Which folder it is, whatever has its name later.
    made: (u64, u64),
}

impl Place {
    fn make(parent: &Path, name: &str) -> io::Result<Self> {
        let parent = parent.canonicalize()?;
        let about = parent.symlink_metadata()?;
        let user = rustix::process::getuid().as_raw();
        let others_write = about.mode() & 0o022 != 0;
        let keeps_ours = about.mode() & 0o1000 != 0;
        // Nobody else can put another folder in the place of ours.
        let is_trusted = about.is_dir()
            && ((about.uid() == user && !others_write)
                || (about.uid() == 0 && (!others_write || keeps_ours)));
        if !is_trusted {
            return Err(io::Error::other("others can change this folder"));
        }
        let folder = parent.join(name);
        DirBuilder::new().mode(0o700).create(&folder)?;
        let about = folder.symlink_metadata()?;
        let place = Self {
            folder,
            made: (about.dev(), about.ino()),
        };
        std::fs::set_permissions(&place.folder, Permissions::from_mode(0o700))?;
        let about = place.folder.symlink_metadata()?;
        if !place.is(&about) || about.uid() != user || about.mode() & 0o777 != 0o700 {
            return Err(io::Error::other("others can enter the folder"));
        }
        if place.socket().as_os_str().len() > LONGEST_PATH {
            return Err(io::Error::other("the path is too long for a socket"));
        }
        Ok(place)
    }

    fn is(&self, about: &std::fs::Metadata) -> bool {
        about.is_dir() && self.made == (about.dev(), about.ino())
    }

    fn socket(&self) -> PathBuf {
        self.folder.join("s")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let about = self.folder.symlink_metadata();
        if about.is_ok_and(|about| self.is(&about)) {
            let _ = std::fs::remove_file(self.socket());
            // Not with what somebody else may have put there.
            let _ = std::fs::remove_dir(&self.folder);
        }
    }
}

/// `ProviderInstanceId`, which the command does not check.
fn is_slug(instance: &ProviderInstanceId) -> bool {
    let id = instance.as_str();
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

struct Shared {
    environment_id: String,
    env: Env,
    access: Access,
    waiting: Semaphore,
}

/// The open socket. It closes when this is dropped.
pub struct Broker {
    endpoint: String,
    stop: CancellationToken,
    running: TaskTracker,
}

impl Broker {
    /// In the first of `parents` that can be trusted and is short enough.
    pub async fn open(
        parents: Vec<PathBuf>,
        environment_id: String,
        env: Env,
        random: &dyn Random,
        access: Access,
    ) -> io::Result<Self> {
        let mut name = [0; 6];
        random.fill(&mut name);
        let name = format!("talia-token-{}", hex(&name));
        let made = tokio::task::spawn_blocking(move || {
            let mut failed = io::Error::from(io::ErrorKind::NotFound);
            for parent in parents {
                match Place::make(&parent, &name) {
                    Ok(place) => return Ok(place),
                    Err(error) => failed = error,
                }
            }
            Err(failed)
        });
        let place = made.await.map_err(io::Error::other)??;
        let path = place.socket();
        let socket = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, Permissions::from_mode(0o600))?;
        let endpoint = path.into_os_string().into_string();
        let endpoint = endpoint.map_err(|_| io::Error::other("the path is not text"))?;

        let (stop, running) = (CancellationToken::new(), TaskTracker::new());
        let shared = Arc::new(Shared {
            environment_id,
            env,
            access,
            waiting: Semaphore::new(MAX_WAITING),
        });
        running.spawn(listen(socket, place, shared, stop.clone(), running.clone()));
        Ok(Self {
            endpoint,
            stop,
            running,
        })
    }

    /// The path of the socket.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Ends every connection and removes the socket. Tokens that are being
    /// renewed are the account's to save (`Account::close`).
    pub async fn close(&self) {
        self.stop.cancel();
        self.running.close();
        self.running.wait().await;
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn listen(
    socket: UnixListener,
    place: Place,
    shared: Arc<Shared>,
    stop: CancellationToken,
    running: TaskTracker,
) {
    let _place = place;
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            accepted = socket.accept() => accepted,
            () = stop.cancelled() => return,
        };
        let Ok((connection, _)) = accepted else {
            tokio::select! {
                () = shared.env.clock.sleep(ACCEPT_PAUSE) => continue,
                () = stop.cancelled() => return,
            }
        };
        let Ok(place) = Arc::clone(&connections).try_acquire_owned() else {
            continue;
        };
        let (shared, stop) = (Arc::clone(&shared), stop.clone());
        running.spawn(async move {
            let _place = place;
            tokio::select! {
                _ = shared.serve(connection) => {}
                () = stop.cancelled() => {}
            }
        });
    }
}

impl Shared {
    async fn serve(&self, mut connection: UnixStream) -> Option<()> {
        let clock = &*self.env.clock;
        let request = read::<Request>(&mut connection, MOST_ASKED);
        let request = timeout(clock, IDLE, request).await??;
        if !request.is_valid()
            || !is_slug(&request.instance_id)
            || request.environment_id != self.environment_id
        {
            return None;
        }
        let _waits = self.waiting.try_acquire().ok()?;
        let token = (self.access)(request.instance_id, request.profile_key);
        let token = timeout(clock, COMMAND_TIMEOUT, token).await??;
        let answer = line(&Answer { token }, MOST_ANSWERED)?;
        let written = async {
            connection.write_all(answer.as_bytes()).await?;
            connection.shutdown().await
        };
        timeout(clock, IDLE, written).await?.ok()
    }
}
