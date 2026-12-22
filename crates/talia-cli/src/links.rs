//! `talia environment link|list|unlink` (`cli/environment.ts`): the other
//! environments that agents here may work in. As upstream's commands, they
//! change this environment's data themselves, with or without a server; the
//! work is `talia-peers`'.
//!
//! **Secrets**: a pairing code goes from the line, the file or stdin to
//! `talia-peers` and nowhere else; nothing here prints or logs one, and a batch
//! names an address by its origin only. **What deletes**: `unlink` removes the
//! link's row and token (`talia-peers`, as the app's does).

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::StreamExt as _;
use talia_contracts_rpc::{
    AuthMcpClientAccess as Access, EnvironmentId, PeerLinkCreateInput, PeerLinkErrorReason,
    PeerLinkSummary,
};
use talia_peers::{Failure as LinkFailure, PeerLinks};
use talia_prims::js;
use talia_store::{StateDir, Store};

use crate::failure::Failure;
use crate::spec::Line;
use crate::theme::read_settings;
use crate::{Around, LocalError, server};

/// Pairings a batch opens at once.
const BATCH_CONCURRENCY: usize = 4;
const GIVE: &str = "Give an address and --pairing-code, or --from <file>.";

/// This environment's links, and the database they are in.
struct Open {
    links: PeerLinks,
    store: Store,
}

async fn open(line: &Line, around: &Around) -> Result<Open, Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let options = server::options(around, &base_dir);
    let state_dir = options.state_dir.clone();
    let cannot = |error: String| Failure::new(format!("Could not open the data: {error}"));
    let beside = async || Store::beside(StateDir::new(&state_dir)).await;
    let store = match server::running(&base_dir) {
        Some(_) => beside().await.map_err(|error| cannot(error.to_string()))?,
        None => match (around.data)(options.clone()).await {
            Ok(store) => store,
            // A server that is still starting has no record yet.
            Err(LocalError::Running(held)) => beside().await.map_err(|_| cannot(held))?,
            Err(LocalError::Failed(error)) => return Err(cannot(error)),
        },
    };
    let settings = read_settings(&state_dir.join("settings.json"));
    let name = settings.ok().and_then(|(_, settings)| {
        let name = settings.get("environmentName")?.as_str()?;
        Some(name.to_owned())
    });
    let environment = talia_web::environment_beside(options, around.env.clone(), name)
        .await
        .map_err(|error| cannot(error.to_string()))?;
    let links = PeerLinks::outside_a_server(
        Arc::new(store.clone()),
        Arc::new(around.env.clone()),
        environment,
        &state_dir,
        around.random.clone(),
    );
    Ok(Open { links, store })
}

/// A refused or unreachable link, as upstream prints it.
fn refused(failure: &LinkFailure) -> Failure {
    Failure::new(format!("\nERROR\n  {}", failure.message))
}

fn access(line: &Line) -> Result<Access, Failure> {
    let named = line.get("access").unwrap_or("approval-required");
    serde_json::from_value(named.into()).map_err(|error| Failure::new(error.to_string()))
}

fn input(
    url: &str,
    alternates: &[&str],
    code: &str,
    access: Access,
) -> Result<PeerLinkCreateInput, Failure> {
    let text = |value: &str| js::trim(value).to_owned().try_into();
    let (Ok(url), Ok(pairing_code)) = (text(url), text(code)) else {
        return Err(Failure::new(GIVE));
    };
    let alternates = alternates
        .iter()
        .map(|url| text(url))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Failure::new(GIVE))?;
    Ok(PeerLinkCreateInput {
        url,
        alternate_urls: Some(alternates),
        pairing_code,
        access,
        expected_environment_id: None,
        expected_label: None,
    })
}

pub(crate) async fn link(line: &Line, around: &Around) -> Result<(), Failure> {
    let url = line.arguments.first().map(String::as_str);
    let code = line.get("pairing-code");
    let alternates: Vec<&str> = line.all("url").collect();
    let access = access(line)?;
    if let Some(from) = line.get("from") {
        if url.is_some() || code.is_some() || !alternates.is_empty() {
            return Err(Failure::new(
                "--from takes its addresses and pairing codes from the file.",
            ));
        }
        let entries = batch_entries(&read_batch(around, from).await?);
        if entries.is_empty() {
            return Err(Failure::new(
                "Nothing to link: expected lines of `<url> <pairing-code>`.",
            ));
        }
        let open = open(line, around).await?;
        let done = link_batch(&open.links, &entries, access).await;
        open.store.close().await;
        return done;
    }
    let (Some(url), Some(code)) = (url, code) else {
        return Err(Failure::new(GIVE));
    };
    let input = input(url, &alternates, code, access)?;
    let open = open(line, around).await?;
    let linked = open.links.link(&input, false).await;
    open.store.close().await;
    let (link, _) = linked.map_err(|failure| refused(&failure))?;
    crate::print(&format!(
        "Linked {} ({}) with {} access, until {}.\n",
        link.label,
        link.environment_id.as_str(),
        link.access.as_str(),
        link.expires_at
    ));
    Ok(())
}

/// A batch's line. No `Debug`: it holds a code.
struct Entry {
    number: usize,
    url: String,
    /// `None` when the line is not an address and a code.
    code: Option<String>,
}

impl Entry {
    /// The address's origin: a username, password, path or query in it may be a
    /// credential, and what is printed is kept in logs.
    fn name(&self) -> String {
        match url::Url::parse(&self.url) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => {
                url.origin().ascii_serialization()
            }
            _ => format!("line {}", self.number),
        }
    }
}

/// One `<url> <pairing-code>` per line; blank lines and `#` comments are skipped.
fn batch_entries(text: &str) -> Vec<Entry> {
    let lines = text.lines().enumerate();
    lines
        .filter_map(|(at, line)| {
            let line = js::trim(line);
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let mut words = line.split_whitespace();
            let url = words.next()?.to_owned();
            let code = words.next().filter(|_| words.next().is_none());
            Some(Entry {
                number: at + 1,
                url,
                code: code.map(str::to_owned),
            })
        })
        .collect()
}

async fn read_batch(around: &Around, from: &str) -> Result<String, Failure> {
    let path = match from {
        "-" => None,
        "~" => around.home.clone(),
        _ => Some(match (from.strip_prefix("~/"), &around.home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(from),
        }),
    };
    let shown = path.clone().unwrap_or_else(|| PathBuf::from("-"));
    // A path as it was given is told back; it is read from where the command runs.
    let cwd = around.cwd.clone();
    let read = tokio::task::spawn_blocking(move || match path {
        Some(path) => std::fs::read(cwd.join(path)),
        None => {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes).map(|_| bytes)
        }
    });
    let read = read
        .await
        .map_err(|error| Failure::new(error.to_string()))?;
    let bytes = read.map_err(|error| {
        let kind = match error.kind() {
            std::io::ErrorKind::NotFound => "NotFound",
            std::io::ErrorKind::PermissionDenied => "PermissionDenied",
            _ => "Unknown",
        };
        let shown = shown.display();
        Failure::new(format!("{kind}: FileSystem.readFile ({shown})"))
    })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `peerLinkFailureKind`, in the words of a batch's line.
fn kind(failure: &LinkFailure) -> &'static str {
    use PeerLinkErrorReason as Reason;
    if failure.answered_as.is_some() {
        return "wrong environment answered";
    }
    match failure.reason {
        Reason::Unreachable | Reason::NotAT3Environment => "unreachable",
        Reason::PairingRejected => "code refused",
        _ => "failed",
    }
}

async fn link_batch(links: &PeerLinks, entries: &[Entry], access: Access) -> Result<(), Failure> {
    let each = entries.iter().map(async |entry| {
        let malformed = || {
            let number = entry.number;
            let text = format!("line {number}: failed: expected `<url> <pairing-code>`");
            (false, text)
        };
        let Some(code) = &entry.code else {
            return malformed();
        };
        let Ok(input) = input(&entry.url, &[], code, access) else {
            return malformed();
        };
        let name = entry.name();
        match links.link(&input, true).await {
            Ok((link, kept)) => {
                let (label, id) = (&link.label, link.environment_id.as_str());
                let text = if kept {
                    format!("{name}: already linked as {label} ({id}), left as it is")
                } else {
                    let access = link.access.as_str();
                    format!("{name}: linked {label} ({id}) with {access} access")
                };
                (true, text)
            }
            Err(failure) => {
                let text = format!("{name}: {}: {}", kind(&failure), failure.message);
                (false, text)
            }
        }
    });
    let outcomes: Vec<(bool, String)> = futures_util::stream::iter(each)
        .buffered(BATCH_CONCURRENCY)
        .collect()
        .await;
    let total = outcomes.len();
    let failed = outcomes.iter().filter(|(linked, _)| !linked).count();
    let lines: Vec<String> = outcomes.into_iter().map(|(_, text)| text).collect();
    crate::print(&format!(
        "{}\n\n{} of {total} linked.\n",
        lines.join("\n"),
        total - failed
    ));
    match failed {
        0 => Ok(()),
        _ => Err(Failure::new(format!(
            "{failed} of {total} environments were not linked."
        ))),
    }
}

fn formatted(links: &[PeerLinkSummary]) -> String {
    if links.is_empty() {
        return "No linked environments.\n".to_owned();
    }
    let entries = links.iter().map(|link| {
        let urls: Vec<&str> = link.urls.iter().map(|url| url.as_str()).collect();
        let error = link.last_error.as_ref();
        let error = error.map_or_else(String::new, |error| format!("\n  last error: {error}"));
        format!(
            "{} ({})\n  {}, access {}, expires {}\n  {}{error}",
            link.label,
            link.environment_id.as_str(),
            link.status.as_str(),
            link.access.as_str(),
            link.expires_at,
            urls.join(", "),
        )
    });
    format!("{}\n", entries.collect::<Vec<_>>().join("\n\n"))
}

pub(crate) async fn list(line: &Line, around: &Around) -> Result<(), Failure> {
    let open = open(line, around).await?;
    let listed = open.links.list().await;
    open.store.close().await;
    let links = listed.map_err(|failure| refused(&failure))?;
    if line.switch("json") {
        let json = serde_json::to_value(&links).map_err(|error| Failure::new(error.to_string()))?;
        crate::print(&format!("{}\n", talia_json::stringify(&json)));
    } else {
        crate::print(&formatted(&links));
    }
    Ok(())
}

pub(crate) async fn unlink(line: &Line, around: &Around) -> Result<(), Failure> {
    let named = line.argument(0);
    let Ok(id) = EnvironmentId::try_from(js::trim(named).to_owned()) else {
        return Err(Failure::new(format!(
            "\nERROR\n  Invalid value for argument <environment-id>: \"{named}\". Expected: \
             Schema validation failed: Expected a non-blank string"
        )));
    };
    let open = open(line, around).await?;
    let done = open.links.unlink(&id).await;
    open.store.close().await;
    let done = done.map_err(|failure| refused(&failure))?;
    let id = id.as_str();
    crate::print(&match (done.removed, done.ended_there) {
        (false, _) => format!("No linked environment {id}.\n"),
        (true, Some(true)) => format!("Forgot {id} and ended its session there.\n"),
        (true, _) => format!(
            "Forgot {id}. It did not answer, so revoke it in that environment's Sharing & access \
             to end its session there.\n"
        ),
    });
    Ok(())
}
