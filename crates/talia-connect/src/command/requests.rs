//! `talia connect --for` and `talia connect request`: this machine asks to join
//! an account that it is not signed in to. Upstream: `cli/connectRequest.ts`.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use talia_kernel::Env;
use talia_prims::{DateTimeUtc, timeout};

use super::{Around, Background, Refused, Running, TEST_SESSION};
use crate::files::{FileError, Files};
use crate::jwt::SigningKey;
use crate::link::LinkError;
use crate::place::Place;
use crate::request::{
    AGAIN, Address, Asker, HostRequest, Reported, Stands, ended, said, thumbprint,
};
use crate::web::Web;

/// How long `unlink` tries to tell the service.
const WITHDRAWS: Duration = Duration::from_secs(5);
/// How long a server may take to see the request; it looks every 2 seconds.
const TAKES_UP: Duration = Duration::from_secs(5);

const ALREADY: &str = "This machine is already linked to Talia Connect. Nothing changed.";
const NONE: &str = "No Talia Connect request on this machine.";
const ENDED: &str = "Talia Connect was ended on this machine meanwhile, so it does not ask any \
    more.";
const RUNS: &str = "talia runs here and links it.";
const NOT_TAKEN_UP: &str = "talia runs here, but has not taken this up yet. It may be a version \
    that cannot: should this machine not be linked after the approval, restart talia.";

/// For scripts and agents. Never holds a secret or the whole address.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Shown<'a> {
    request_id: &'a str,
    status: Stands,
    code: String,
    r#for: &'a str,
    expires_at: &'a str,
    last_error: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service: Option<String>,
}

impl<'a> Shown<'a> {
    pub(super) fn of(request: &'a HostRequest) -> Self {
        Self {
            request_id: &request.id,
            status: request.status,
            code: request.code(),
            r#for: &request.masked_address,
            expires_at: &request.expires_at,
            last_error: request.last_error.as_deref(),
            service: None,
        }
    }

    fn json(&self) -> Result<String, Refused> {
        Ok(talia_json::to_string_pretty(self)? + "\n")
    }
}

/// What this machine shows the service in place of a sign-in.
struct Machine<'a> {
    web: Web,
    key: SigningKey,
    environment_id: String,
    env: &'a Env,
}

impl<'a> Machine<'a> {
    async fn of(around: &'a Around<'_>) -> Result<Self, Refused> {
        let random = Arc::clone(&around.random);
        let files = around.files();
        let key = files.aside(move |files| files.key(random.as_ref()));
        Ok(Self {
            web: Web::new(Arc::clone(&around.env.clock))?,
            key: key.await?,
            environment_id: around.environment_id().await?,
            env: &around.env,
        })
    }

    fn asker(&self) -> Asker<'_> {
        Asker {
            web: &self.web,
            key: &self.key,
            environment_id: &self.environment_id,
            env: self.env,
        }
    }
}

fn failed(error: &LinkError) -> Refused {
    Refused::Failed(error.to_string())
}

/// What became of a request that the service has.
enum Kept {
    Yes,
    /// `unlink` or `logout` came between.
    Ended,
    /// The request before it got its yes, or somebody linked the machine.
    Linked,
}

fn already(json: bool) -> Result<String, Refused> {
    if !json {
        return Ok(format!("{ALREADY}\n"));
    }
    let said = serde_json::json!({"status": "already_linked", "message": ALREADY});
    Ok(talia_json::to_string(&said)? + "\n")
}

pub(super) async fn ask(
    around: &Around<'_>,
    address: &Address,
    json: bool,
) -> Result<String, Refused> {
    let place = Place::read(around.variable)?;
    let files = around.files();
    // A link stays. Ending it first is for the person to decide.
    if files.is_linked()? {
        return already(json);
    }
    if let Some(own) = talia_tunnel::Files::of(&around.state_dir).chosen()? {
        return Err(Refused::OwnTunnel(own.host));
    }
    let machine = Machine::of(around).await?;
    let host_key_thumbprint = thumbprint(&machine.key.public_pem());
    let host_key_thumbprint = host_key_thumbprint
        .ok_or_else(|| Refused::Failed("This machine has no key.".to_owned()))?;

    let _one = files.aside(|files| files.lock_asking()).await?;
    // Before the service is asked: whatever ends comes after that, ends this.
    let (ends, wish, before) = (files.ends()?, files.wish()?, files.open_request()?);
    let reported = Reported::of(&around.host_name, around.version);
    let asker = machine.asker();
    let created = asker.create(&place.service, address, &reported);
    let view = created.await.map_err(|error| failed(&error))?;
    let request = HostRequest {
        id: view.request_id,
        service: place.service,
        host_key_thumbprint,
        masked_address: address.masked(),
        status: view.status,
        expires_at: view.expires_at,
        last_error: None,
        ends,
        wish: None,
        server: None,
    };
    let (keep, had_wish) = (request.clone(), wish.is_some());
    let kept = files.aside(move |files| {
        let _one = files.lock_wish()?;
        let wish = files.wish()?;
        if files.ends()? != ends || (had_wish && wish.is_none()) {
            return Ok(Kept::Ended);
        }
        if files.is_linked()? {
            return Ok(Kept::Linked);
        }
        let wish = wish.map(|wish| wish.since);
        files.set_request(&HostRequest { wish, ..keep })?;
        Ok::<_, FileError>(Kept::Yes)
    });
    let kept = kept.await;
    if !matches!(kept, Ok(Kept::Yes)) {
        // Nothing here will ask how it stands, so it links nothing. The account
        // need not show it either.
        let _ = asker.cancel(&request).await;
    }
    match kept? {
        Kept::Yes => {}
        Kept::Ended => return Err(Refused::Failed(ENDED.to_owned())),
        Kept::Linked => return already(json),
    }
    if let Some(before) = before.filter(|before| before.id != request.id) {
        let _ = asker.cancel(&before).await;
    }

    // Said at once: what follows can take minutes, and whoever runs this may not
    // wait for the answer.
    (around.screen.say)(&format!(
        "Asked the account for {}. Verification code: {}\nMaking sure that talia runs here ...",
        request.masked_address,
        request.code()
    ));
    let (program, runs) = tokio::join!(
        around.host.tunnel_program(),
        served(around, &files, &request.id)
    );
    if let Err(why) = program {
        (around.screen.say)(&format!(
            "The program for the tunnel could not be fetched yet: {why} talia tries again after \
             the approval."
        ));
    }
    let runs = runs?;
    let shown = Shown {
        service: Some(runs.clone()),
        ..Shown::of(&request)
    };
    if json {
        return shown.json();
    }
    Ok(format!(
        "Asked to add this machine to the Talia Connect account for {}.\n\n  Verification code  \
         {}\n  Expires            {}\n\nOn a device signed in to that account, open {}, check that \
         the code matches, and add the machine.\nIt connects by itself after approval, even after \
         a restart. This command can exit now.\n{runs}\nCheck: `talia connect request status`\n",
        request.masked_address, shown.code, request.expires_at, place.page
    ))
}

/// Makes sure that a server is there after this command, which asks how the
/// request with this id stands, and says what is so.
async fn served(around: &Around<'_>, files: &Files, id: &str) -> Result<String, Refused> {
    Ok(match around.running()? {
        Some(Running {
            test_session: true, ..
        }) => TEST_SESSION.to_owned(),
        Some(running) => {
            let ours = |request: &HostRequest| {
                let server = request.server;
                server.is_some_and(|server| running.pid.is_none_or(|pid| pid == server))
            };
            let taken_up = around.wait(TAKES_UP, || {
                let now = files.request().ok().flatten()?;
                (now.id == id && ours(&now)).then_some(RUNS)
            });
            taken_up.await.unwrap_or(NOT_TAKEN_UP).to_owned()
        }
        None => match around.host.background().await {
            Background::Runs(how) => how,
            Background::Unavailable => "No background service on this machine. Keep `talia serve` \
                                        running so it can link after approval."
                .to_owned(),
            Background::Failed(why) => format!(
                "Background service not ready: {why} Start `talia serve` to finish linking."
            ),
            Background::Stuck(why) => format!(
                "Background service not ready: {why} This machine is linked once the service \
                 runs: `talia service status` says how it is."
            ),
        },
    })
}

fn found(around: &Around<'_>) -> Result<HostRequest, Refused> {
    let request = around.files().request()?;
    request.ok_or_else(|| Refused::Failed(NONE.to_owned()))
}

fn describe(request: &HostRequest) -> String {
    let why = request.last_error.as_deref();
    match (request.status, why) {
        (Stands::Pending, None) => "Waiting for approval.".to_owned(),
        (Stands::Pending, Some(why)) => format!("Waiting for approval. Last check: {why}"),
        (Stands::Approved, None) => "Approved. Linking now.".to_owned(),
        (Stands::Approved, Some(why)) => {
            format!("Approved. Linking failed and will retry: {why}")
        }
        (Stands::Linked, _) => "Linked. This machine is on Talia Connect.".to_owned(),
        (Stands::Cancelled, None) => "Cancelled.".to_owned(),
        (Stands::Cancelled, Some(why)) => format!("Cancelled. {why}"),
        (Stands::Rejected, why) => format!("Rejected. {}", why.unwrap_or(AGAIN)),
        (Stands::Expired, why) => format!("Expired. {}", why.unwrap_or(AGAIN)),
        (Stands::Failed, why) => format!("Failed. {}", why.unwrap_or(AGAIN)),
    }
}

/// The server keeps it up to date. Only that its time is over is seen here.
pub(super) fn status(around: &Around<'_>, json: bool) -> Result<String, Refused> {
    let mut request = found(around)?;
    let now = DateTimeUtc::now(around.env.clock.as_ref());
    if request.status.is_open() && request.is_over(now) {
        request.status = Stands::Expired;
        request.last_error = None;
    }
    let shown = Shown::of(&request);
    if json {
        return shown.json();
    }
    Ok(format!(
        "Talia Connect request for {}\n  Status             {}\n  Verification code  {}\n  Expires \
         \x20          {}\n",
        request.masked_address,
        describe(&request),
        shown.code,
        request.expires_at
    ))
}

pub(super) async fn cancel(around: &Around<'_>, json: bool) -> Result<String, Refused> {
    let mut request = found(around)?;
    if request.status.is_open() {
        let machine = Machine::of(around).await?;
        let status = match machine.asker().cancel(&request).await {
            Ok(view) => view.status,
            // As long as the service has not said so, it is not cancelled.
            Err(error) => ended(&error).ok_or_else(|| failed(&error))?,
        };
        let id = request.id.clone();
        // A yes that was used is left to the server, which may be at the link.
        let changed = if status == Stands::Linked {
            None
        } else {
            let files = around.files();
            let changed = files.aside(move |files| {
                files.change_request(&id, |request| {
                    request.status = status;
                    request.last_error = None;
                })
            });
            changed.await?
        };
        request = changed.unwrap_or(HostRequest { status, ..request });
    }
    if json {
        return Shown::of(&request).json();
    }
    Ok(if request.status == Stands::Cancelled {
        "Request cancelled. It cannot be approved now.\n".to_owned()
    } else {
        format!("The request was already {}.\n", request.status.word())
    })
}

/// Tells the service of a request that `unlink` has ended here. What it says is
/// for the person.
pub(super) async fn withdraw(around: &Around<'_>, request: &HostRequest) -> String {
    let clock = around.env.clock.as_ref();
    let asked = async {
        let machine = Machine::of(around).await?;
        let answer = machine.asker().cancel(request).await;
        Ok::<_, Refused>(answer)
    };
    let whose = &request.masked_address;
    let done = format!("✓ The request to join the account for {whose} is ended.\n");
    let why = match timeout(clock, WITHDRAWS, asked).await {
        Some(Ok(answer)) => match (said(&answer), answer) {
            (Some(Stands::Linked), _) => {
                return format!(
                    "{done}It was approved just before that, so that account may still list this \
                     machine. Remove it there.\n"
                );
            }
            (None, Err(error)) => error.to_string(),
            _ => return done,
        },
        Some(Err(error)) => error.to_string(),
        None => "Talia Connect did not answer in time.".to_owned(),
    };
    format!(
        "{done}The account may still show it until {}, but it cannot link this machine any more. \
         {why}\n",
        request.expires_at
    )
}
