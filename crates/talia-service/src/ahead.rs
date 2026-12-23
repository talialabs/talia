//! SECURITY: a server that runs as the service looks for a newer release of its
//! own channel, fetches and checks it, and keeps it (`waiting.rs`). It installs
//! nothing, uses nobody's token, and takes the way of `talia update`
//! (`fetch.rs`) step for step: what that refuses, this never offers.
//! Upstream: `stageLatest` in `cloud/selfUpdate.ts`.

use std::path::Path;

use serde_json::Value;

use crate::command::{self, APPS};
use crate::fetch::{self, Fetch};
use crate::github::GitHub;
use crate::manager::Manager;
use crate::progress::Progress;
use crate::release::{self, Channel};
use crate::staging::Staging;
use crate::{Around, Install, Refused, Service, waiting};

/// What a talia is called with for the version its server says (`serverVersion`).
pub const SPEAKS: [&str; 2] = ["service", "server-version"];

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
    command::check_installed(around, &options.base_dir)?;
    fetch::check_web_app(around, &options)?;
    Ok((service, options))
}

/// The version that waits and is newer than this program.
pub(crate) fn newer(around: &Around) -> Option<waiting::Release> {
    let own = own_release(around)?;
    if forbidden(around, Channel::of(own)).is_some() {
        return None;
    }
    waiting::there(around).filter(|there| {
        release::compare(&there.version, own).is_gt()
            && Channel::of(&there.version) == Channel::of(own)
    })
}

/// Looks once. `refused` is the release that failed its checks last. Gives the
/// one that waits afterwards.
pub(crate) async fn look(
    around: &Around,
    speaks: &str,
    refused: &mut Option<String>,
) -> Result<Option<waiting::Release>, Refused> {
    let Some(own) = own_release(around) else {
        return Ok(None);
    };
    let channel = Channel::of(own);
    if let Some(why) = forbidden(around, channel) {
        return Err(Refused(why));
    }
    let (_, options) = service(around).await?;
    let (os, arch) = around.machine;
    let platform = release::platform(os, arch).unwrap_or_default();

    let ask = Fetch::ahead(options.base_dir.clone());
    let github = GitHub::new(around, None).map_err(Refused)?;
    let found = fetch::newest(&ask, around, &github, channel).await?;
    let version = found.version().unwrap_or_default();
    let there = newer(around);
    // One that was installed at a terminal meanwhile, or that is of another
    // channel, only takes room.
    if there.is_none() && waiting::there(around).is_some() {
        let lock = command::lock(around)?;
        waiting::remove(around, &lock)
            .map_err(|error| Refused(format!("Could not remove an old package: {error}")))?;
    }
    let newest = there.as_ref().map_or(own, |there| &there.version);
    if !release::is_exact(version) || release::compare(version, own).is_le() {
        return Ok(there);
    }
    let is_whole = there
        .as_ref()
        .is_some_and(|there| waiting::package(around, there).is_ok());
    if is_whole && release::compare(version, newest).is_le() {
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
            return Err(unfit.why);
        }
    };
    let checked = around.check_database(&options.base_dir, &package).await;
    if let Err(why) = checked {
        *refused = Some(mark);
        return Err(why);
    }
    let release = waiting::Release {
        version: version.to_owned(),
        speaks: says(around, &package).await.unwrap_or(speaks.to_owned()),
    };
    waiting::keep(around, &package, &release, &staging.lock)
        .map_err(|error| Refused(format!("Could not keep talia {version}: {error}")))?;
    Ok(Some(release))
}

/// What the server of the package will say it is, which a client waits for.
/// None: a version from before that question.
async fn says(around: &Around, package: &Path) -> Option<String> {
    let program = package.join("talia");
    let ran = around.ask_program(&program, &SPEAKS).await?;
    let version = ran.trim();
    release::is_exact(version).then(|| version.to_owned())
}
