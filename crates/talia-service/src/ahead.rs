//! SECURITY: a server that runs as the service, or that somebody started by hand
//! and that can be replaced all the same (`by_hand.rs`), looks for a newer release of its
//! own channel, fetches and checks it, and keeps it (`waiting.rs`). It installs
//! nothing, uses nobody's token, and takes the way of `talia update`
//! (`fetch.rs`) step for step: what that refuses, this never offers.
//! Upstream: `stageLatest` in `cloud/selfUpdate.ts`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use talia_prims::timeout;

use crate::command::{self, APPS};
use crate::fetch::{self, Fetch, Unfit};
use crate::github::GitHub;
use crate::manager::Manager;
use crate::progress::Progress;
use crate::release::{self, Channel};
use crate::staging::Staging;
use crate::{Around, Install, Refused, Service, waiting};

/// What a talia is called with for the version its server says (`serverVersion`).
pub const SPEAKS: [&str; 2] = ["service", "server-version"];

/// How long somebody who pressed waits for GitHub.
const SOON: Duration = Duration::from_secs(10);

/// The release that this program is of, if it can update itself at all: a
/// version that `scripts/install` put there from a release, on a machine that
/// releases are for. Upstream looks for no newer preview, and so no preview
/// updates itself.
pub(crate) fn own_release(around: &Around) -> Option<&str> {
    let own = release::of_package(&around.own)?;
    let (os, arch) = around.machine;
    release::platform(os, arch)?;
    let folder = around.program_file.as_ref()?.parent()?;
    let apps = around.home.join(APPS).canonicalize().ok()?;
    let is_version = folder.canonicalize().ok()?.parent() == Some(&*apps);
    (is_version && !around.has_folder() && Channel::of(own) != Channel::Preview).then_some(own)
}

/// Why the talia that runs here cannot update itself, for the person who would
/// press for it. `serves`: it runs as the service, or somebody started it as a
/// server of its own, of which `by_hand.rs` says more.
pub(crate) fn why_not(around: &Around, serves: bool) -> Option<&'static str> {
    let folder = around.program_file.as_ref().and_then(|file| file.parent());
    // Beside the app, in what its releases are on a Mac and on Linux.
    if folder.is_some_and(|it| it.ends_with("Contents/MacOS") || it.join("talia-desktop").exists())
    {
        return Some("It is part of the talia app on that machine and is updated with it.");
    }
    let (os, arch) = around.machine;
    if release::platform(os, arch).is_none() {
        return Some("There are no releases of talia for this kind of machine.");
    }
    let Some(own) = release::of_package(&around.own) else {
        return Some(
            "This talia was built from source. `talia update --allow-downgrade` on that machine \
             installs a release in its place.",
        );
    };
    if Channel::of(own) == Channel::Preview {
        return Some("A preview does not update itself. Run `talia update` on that machine.");
    }
    if !serves {
        return Some(
            "talia was started by hand there, not as its background service. Stop it, run `talia \
             update` on that machine, and start it again.",
        );
    }
    own_release(around)
        .is_none()
        .then_some("This talia is not the installed one. Run `talia update` on that machine.")
}

/// Why the organisation that manages this machine allows no update to
/// `channel` (`managedUpdateRefusal`). talia reads the file of upstream's policy
/// for this alone. One that cannot be read forbids it: upstream's server does
/// not even start then.
pub(crate) fn forbidden(around: &Around, channel: Channel) -> Option<String> {
    let folder = match around.launchd {
        true => "Library/Application Support/T3Code/policy.json",
        false => "etc/t3code/policy.json",
    };
    // A profile of a Mac, in a format of its own.
    let profile = "Library/Managed Preferences/com.t3tools.t3code.plist";
    let read = |path: &str| match std::fs::read(around.root.join(path)) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(Vec::new()),
    };
    if around.launchd && read(profile).is_some() {
        return Some("A profile manages updates on this Mac.".to_owned());
    }
    let policy: Value = talia_json::from_slice(&read(folder)?).unwrap_or_default();
    let organization = policy["organization"]
        .as_str()
        .unwrap_or("Your organization");
    let manages = format!("{organization} manages T3 Code updates.");
    let updates = &policy["limits"]["updates"];
    if !policy.is_object() || updates["mode"] == "off" {
        return Some(manages);
    }
    if !updates["feedUrl"].is_null() {
        // A mirror of its own, which has no talia.
        return Some(format!(
            "{manages} They come from an address of its own, where talia does not look."
        ));
    }
    (updates["allowNightly"] == false && channel != Channel::Stable)
        .then(|| format!("{manages} Only stable releases can be installed."))
}

/// The service that this server is, with its options, when an update of it can
/// be begun: the same checks as before a download of `talia update`.
pub(crate) async fn service(around: &Around) -> Result<(Service<'_>, Install), Refused> {
    let manager = Manager::reach(around).await.map_err(|why| why.why)?;
    let service = Service::new(around, manager).await;
    let options = service
        .installed()?
        .ok_or_else(|| service.not_installed())?;
    // What this program does not know in a newer one came with it.
    if installed(around).is_none() {
        command::check_installed(around, &options.base_dir)?;
    }
    fetch::check_web_app(around, &options)?;
    Ok((service, options))
}

/// What a newer release has to be newer than: this program, which is `own`, and
/// the installed version, which somebody can have changed without a restart.
/// None: that is not a release.
fn current(around: &Around, own: &str) -> Option<String> {
    let installed = around.release_in(&around.installed_folder()?)?;
    let is_newer = release::compare(&installed, own).is_gt();
    Some(if is_newer { installed } else { own.to_owned() })
}

/// The installed version, when it is newer than this server, which somebody
/// started by hand: `talia update` in a terminal restarts only the service, and
/// another server of this installation can have brought it. Then nothing is
/// fetched, and the restart is all that is left to do.
pub(crate) fn installed(around: &Around) -> Option<(PathBuf, String)> {
    around.by_hand.as_ref()?;
    let own = own_release(around)?;
    let folder = around.installed_folder()?;
    let version = around.release_in(&folder)?;
    let apps = around.home.join(APPS).canonicalize().ok()?;
    let channel = Channel::of(own);
    let is_newer = release::is_exact(&version)
        && Channel::of(&version) == channel
        && release::compare(&version, own).is_gt();
    let is_there = is_newer && folder.parent() == Some(&*apps);
    (is_there && forbidden(around, channel).is_none()).then_some((folder, version))
}

/// The version that waits and is newer than what is here.
pub(crate) fn newer(around: &Around) -> Option<waiting::Release> {
    let own = own_release(around)?;
    if forbidden(around, Channel::of(own)).is_some() {
        return None;
    }
    let current = current(around, own)?;
    waiting::there(around).filter(|there| {
        release::compare(&there.version, &current).is_gt()
            && Channel::of(&there.version) == Channel::of(own)
    })
}

/// Nothing waits any more, unless somebody else has the lock.
pub(crate) fn throw_away(around: &Around) -> Result<(), Refused> {
    let lock = command::lock(around)?;
    waiting::remove(around, &lock)
        .map_err(|error| Refused(format!("Could not remove an old package: {error}")))
}

/// Whether GitHub says that `waits` is no release any more: the newest one of
/// its channel is older, or there is none. False also when it does not answer.
pub(crate) async fn is_withdrawn(around: &Around, waits: &waiting::Release) -> bool {
    let ask = Fetch::ahead(around.home.join(".talia"));
    let Ok(github) = GitHub::new(around, None) else {
        return false;
    };
    let newest = fetch::newest(&ask, around, &github, Channel::of(&waits.version));
    match timeout(&*around.clock, SOON, newest).await {
        Some(Ok(found)) => is_older(found.version(), waits),
        Some(Err(missing)) => missing.is_none,
        None => false,
    }
}

fn is_older(newest: Option<&str>, waits: &waiting::Release) -> bool {
    newest.is_some_and(|newest| {
        release::is_exact(newest) && release::compare(newest, &waits.version).is_lt()
    })
}

/// Looks once. `refused` is the release that failed its checks last. Gives the
/// one that waits afterwards.
pub(crate) async fn look(
    around: &Around,
    speaks: &str,
    refused: &mut Option<String>,
) -> Result<Option<waiting::Release>, Unfit> {
    let Some(own) = own_release(around) else {
        return Ok(None);
    };
    let channel = Channel::of(own);
    if let Some(why) = forbidden(around, channel) {
        return Err(Refused(why).into());
    }
    let (_, options) = service(around).await?;
    let (os, arch) = around.machine;
    let platform = release::platform(os, arch).unwrap_or_default();

    let ask = Fetch::ahead(options.base_dir.clone());
    let github = GitHub::new(around, None).map_err(Refused)?;
    let found = match fetch::newest(&ask, around, &github, channel).await {
        Ok(found) => Some(found),
        Err(missing) if missing.is_none => None,
        Err(missing) => return Err(missing.why.into()),
    };
    let mut there = newer(around);
    if let Some(waits) = &there {
        let is_withdrawn = found
            .as_ref()
            .is_none_or(|found| is_older(found.version(), waits));
        if is_withdrawn || waiting::package(around, waits).await.is_err() {
            there = None;
        }
    }
    // One that was withdrawn or is not whole, that was installed at a terminal
    // meanwhile, or that is of another channel.
    if there.is_none() && waiting::there(around).is_some() {
        throw_away(around)?;
    }
    let (Some(found), Some(current)) = (found, current(around, own)) else {
        return Ok(None);
    };
    let version = found.version().unwrap_or_default();
    let newest = there.as_ref().map_or(&current, |there| &there.version);
    if !release::is_exact(version) || release::compare(version, newest).is_le() {
        return Ok(there);
    }
    let mark = fetch::mark(&found);
    if refused.as_ref() == Some(&mark) {
        return Ok(there);
    }

    let staging = Staging::new(around)?;
    let mut progress = Progress::new(around);
    let fetched = fetch::fetched(
        around,
        &github,
        &found,
        version,
        platform,
        &staging,
        &mut progress,
    )
    .await;
    let package = match fetched {
        Ok(package) => package,
        Err(unfit) => {
            if unfit.for_good {
                *refused = Some(mark);
            }
            return Err(unfit);
        }
    };
    let checked = around.check_database(&options.base_dir, &package).await;
    if let Err(unfit) = checked {
        if unfit.for_good {
            *refused = Some(mark);
        }
        return Err(unfit);
    }
    let speaks = says(around, &package).await.unwrap_or(speaks.to_owned());
    let kept = waiting::keep(around, &package, (version, speaks), &staging.lock).await;
    kept.map(Some)
        .map_err(|error| Refused(format!("Could not keep talia {version}: {error}")).into())
}

/// What the server of the package will say it is, which a client waits for.
/// None: a version from before that question.
pub(crate) async fn says(around: &Around, package: &Path) -> Option<String> {
    let program = package.join("talia");
    let ran = around.ask_program(&program, &SPEAKS).await?;
    let version = ran.trim();
    release::is_exact(version).then(|| version.to_owned())
}
