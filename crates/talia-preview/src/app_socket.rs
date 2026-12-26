//! How the app on this computer becomes the one that draws tabs.
//!
//! Security-relevant: whoever is taken in sees the pages agents open and what
//! they type there, and says what those pages are. It takes two things:
//!
//! - **It runs on this computer as the user the server runs as.** The app
//!   shows it by coming through a socket in the server's own state directory,
//!   which nobody else can enter and no network leads to; the system is asked
//!   as well whose process it is. An address would not do: a proxy and a
//!   tunnel come from 127.0.0.1 too. The app finds the socket itself, in the
//!   state directory it knows, and never by a path that a server names.
//! - **Its sign-in may operate the preview.** It says so with the request, as
//!   to any route, so that what is shown is shown for that very sign-in and
//!   cannot be used by another server the app talks to.
//!
//! The same route on the server's port knows no such app and refuses.

use std::fs::Permissions;
use std::io;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Request};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::json;
use talia_auth::TicketUse;
use talia_prims::Clock;
use tokio::net::{UnixListener, UnixStream, unix};
use tokio::sync::mpsc;

use crate::desktop::Line;
use crate::feature::{Services, Shared};

pub(crate) const PATH: &str = "/api/preview/app";
/// The socket, in the state directory.
const NAME: &str = "preview-app.sock";
/// Between two tries when no connection can be taken.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// How a request came, which only the listener that took it can say.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Came {
    /// Through the socket: a process of this user on this computer.
    ThroughTheSocket,
    ThroughThePort,
}

fn refusal(status: StatusCode, message: &str) -> Response {
    let kind = [(header::CONTENT_TYPE, "text/plain")];
    (status, kind, message.to_owned()).into_response()
}

pub(crate) async fn serve(services: &Services, came: Came, request: Request) -> Response {
    let (mut parts, _) = request.into_parts();
    let session = match services
        .auth
        .authenticate_upgrade(&parts, TicketUse::Media)
        .await
    {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    if !session.has_scope("preview:operate") {
        let body = json!({
            "_tag": "EnvironmentScopeRequiredError",
            "code": "insufficient_scope",
            "requiredScope": "preview:operate",
            "requiredPermission": "preview:operate",
            "traceId": services.uuids.v4().replace('-', ""),
        });
        let kind = [(header::CONTENT_TYPE, "application/json")];
        return (StatusCode::FORBIDDEN, kind, talia_json::stringify(&body)).into_response();
    }
    // The one place that says which apps may draw this server's tabs.
    if came != Came::ThroughTheSocket {
        let said = "Only the app on the server's own computer draws its tabs.";
        return refusal(StatusCode::FORBIDDEN, said);
    }
    let watched = services.auth.watched(&session).await;
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(refusal) => return refusal.into_response(),
    };
    // Given back if the upgrade comes to nothing.
    let Some((line, messages)) = services.desktop.connect() else {
        let said = "Another app draws this server's tabs.";
        // It comes again every ten seconds, and says the reason itself.
        tracing::debug!(
            "an app on this computer was refused as the one for browser tabs: another has them"
        );
        return refusal(StatusCode::CONFLICT, said);
    };
    let stopping = services.stopping.clone();
    upgrade
        // As with the server's own browser: a page decides how long some
        // messages are, and one over a limit would end this for all tabs.
        .max_message_size(usize::MAX)
        .max_frame_size(usize::MAX)
        .on_upgrade(move |socket| async move {
            tracing::info!("the app on this computer draws the browser tabs from now on");
            let why = tokio::select! {
                () = carry(socket, line, messages) => "it left",
                () = watched.ended.cancelled() => "its sign-in ended",
                () = stopping.cancelled() => "the server stops",
            };
            tracing::info!(
                why,
                "the app on this computer draws no browser tabs any more"
            );
        })
}

/// Passes on what the app and the server say, a JSON text each, until the app
/// leaves.
async fn carry(socket: WebSocket, line: Line, mut messages: mpsc::UnboundedReceiver<String>) {
    let (mut to_app, mut from_app) = socket.split();
    let down = async {
        while let Some(message) = messages.recv().await {
            if to_app.send(Message::Text(message.into())).await.is_err() {
                break;
            }
        }
    };
    let up = async {
        while let Some(Ok(message)) = from_app.next().await {
            match message {
                Message::Text(said) if line.hear(&said) => {}
                Message::Text(_) => {
                    tracing::warn!("the app that draws browser tabs sent what is no JSON");
                    break;
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    };
    tokio::select! {
        () = down => {}
        () = up => {}
    }
}

/// Takes in only processes of the user the server runs as.
struct Own {
    listener: UnixListener,
    clock: Arc<dyn Clock>,
}

impl axum::serve::Listener for Own {
    type Io = UnixStream;
    type Addr = unix::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let own = rustix::process::getuid().as_raw();
        loop {
            match self.listener.accept().await {
                Ok((stream, address)) => match stream.peer_cred() {
                    Ok(peer) if peer.uid() == own => return (stream, address),
                    _ => tracing::warn!("another user's process came to the app's socket"),
                },
                Err(error) => {
                    tracing::debug!(%error, "the app's socket took no connection");
                    self.clock.sleep(ACCEPT_PAUSE).await;
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

/// Makes the socket. The state directory is this server's alone while it runs
/// (its owner lock), so a socket that is there is one of a server that died.
fn bind(state_dir: &Path) -> io::Result<(UnixListener, Named)> {
    let path = state_dir.join(NAME);
    match path.symlink_metadata() {
        Ok(about) if about.file_type().is_socket() => std::fs::remove_file(&path)?,
        Ok(_) => return Err(io::Error::other("something else has the socket's name")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    let about = path.symlink_metadata()?;
    let made = (about.dev(), about.ino());
    Ok((listener, Named { path, made }))
}

/// The socket's name, taken away with this.
struct Named {
    path: PathBuf,
    /// Which file it is: a server that lost the directory to another one must
    /// leave that one's.
    made: (u64, u64),
}

impl Drop for Named {
    fn drop(&mut self) {
        let about = self.path.symlink_metadata();
        if about.is_ok_and(|about| (about.dev(), about.ino()) == self.made) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Listens for the app until the server stops. A server without the socket
/// draws every tab itself.
pub(crate) fn listen(shared: &Shared) {
    let services = shared.get();
    let (listener, named) = match bind(&services.state_dir) {
        Ok(made) => made,
        Err(error) => {
            tracing::warn!(%error, "the app on this computer cannot draw browser tabs");
            return;
        }
    };
    let own = Own {
        listener,
        clock: Arc::clone(&services.clock),
    };
    let serving = shared.clone();
    let route = get(move |request: Request| {
        let services = serving.clone();
        async move { serve(services.get(), Came::ThroughTheSocket, request).await }
    });
    let stopping = services.stopping.clone();
    tokio::spawn(async move {
        let _named = named;
        tokio::select! {
            _ = axum::serve(own, Router::new().route(PATH, route)) => {}
            () = stopping.cancelled() => {}
        }
    });
}
