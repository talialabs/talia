//! `talia update`: the newest release for this machine, fetched, checked and
//! installed. Upstream: `cli/update.ts`, whose order and words this keeps.
//! Upstream fetches into its own home; here `scripts/install` installs what was
//! fetched, by `talia service update` where talia is a service.
//!
//! SECURITY: this downloads a program that then runs as the user. The order:
//!
//! 1. the release and its files, from GitHub's list ([`GitHub`]);
//! 2. what is installed, and the question whether to go on;
//! 3. `SHA256SUMS`, and the download itself, up to the size in the list;
//! 4. its SHA-256 against `SHA256SUMS` and against GitHub's own ([`expected`]);
//! 5. unpacked into a private folder ([`Staging`]), its version and machine;
//! 6. whether it can go on with the database, for which the new program runs;
//! 7. only then is something changed that was there.

use std::path::{Path, PathBuf};

use talia_prims::DateTimeUtc;

use crate::github::{Failure, GitHub, REPOSITORY, Token};
use crate::manager::{self, Manager, State};
use crate::progress::{Progress, Stage};
use crate::release::{self, Asset, CHECKSUMS, Channel, Release};
use crate::staging::{self, Staging};
use crate::update::Underway;
use crate::{
    Answer, Around, Install, Refused, Service, command, folder_option, one_line, server, shown,
};

/// Over five times what a download has today.
const DOWNLOAD_LIMIT: u64 = 1 << 30;
const CHECKSUMS_LIMIT: u64 = 64 << 10;
/// As upstream looks for a version (`resolveNewestVersion`).
const PAGES: u32 = 10;
const PAGE: u32 = 100;

/// What `talia update` was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    /// None: the one of the installed version.
    pub channel: Option<Channel>,
    pub allow_downgrade: bool,
    /// Restart the service without asking.
    pub yes: bool,
    pub token: Option<Token>,
    /// None: the usual data folder, or that of the service.
    pub base_dir: Option<PathBuf>,
}

impl Fetch {
    /// What a server asks for that looks ahead: its own channel, never older,
    /// and nobody's token.
    pub(crate) fn ahead(base_dir: PathBuf) -> Self {
        Self {
            channel: None,
            allow_downgrade: false,
            yes: true,
            token: None,
            base_dir: Some(base_dir),
        }
    }

    /// `talia update` with `options`, for the data folder that was named.
    fn command(&self, options: &str, around: &Around) -> String {
        let folder = self.base_dir.as_ref();
        let folder = folder.map(|folder| folder_option(&around.home, folder));
        around.command(&format!("update{options}{}", folder.unwrap_or_default()))
    }

    /// The same command with a token. It is not in the arguments, which every
    /// user of the machine can read, as it is in upstream's.
    fn with_token(&self, around: &Around) -> String {
        let update = self.command("", around);
        let mut words = format!("GH_TOKEN=\"$(gh auth token)\" {update}");
        if let Some(channel) = self.channel {
            words.push_str(&format!(" --channel {}", channel.name()));
        }
        if self.allow_downgrade {
            words.push_str(" --allow-downgrade");
        }
        if self.yes {
            words.push_str(" --yes");
        }
        words
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(why.into()))
}

/// What is installed here, and how it runs.
struct Here<'a> {
    /// None: talia does not run as a service, or as one of another home.
    service: Option<(Service<'a>, Install, State)>,
    /// What to say of a service that is left alone.
    note: String,
    base_dir: PathBuf,
}

pub(crate) async fn run(fetch: &Fetch, around: &Around) -> Result<String, Refused> {
    let mut progress = Progress::new(around);
    let done = update(fetch, around, &mut progress).await;
    progress.finish();
    done
}

async fn update(
    fetch: &Fetch,
    around: &Around,
    progress: &mut Progress,
) -> Result<String, Refused> {
    let (os, arch) = around.machine;
    let Some(platform) = release::platform(os, arch) else {
        return refuse(format!(
            "There is no download of talia for this machine ({os} on {arch}): releases are for \
             Linux on x64 and arm64, and for Macs with Apple silicon. See docs/running.md for how \
             to build one."
        ));
    };
    let installed = around.installed_folder().map(|folder| {
        let text = (around.version_of)(&folder.join("talia"));
        (folder, text)
    });
    // Without an installed one, this program is what there is.
    let current = installed.as_ref().map_or(&around.own, |(_, text)| text);
    let current_release = release::of_package(current);
    let own_release = release::of_package(&around.own);
    let current_channel = Channel::of(current_release.or(own_release).unwrap_or_default());
    let channel = fetch.channel.unwrap_or(current_channel);

    let github = GitHub::new(around, fetch.token.as_ref()).map_err(Refused)?;
    progress.status("Checking for updates...");
    let found = newest(fetch, around, &github, channel).await;
    progress.finish();
    let found = found.map_err(|missing| missing.why)?;
    let Some(version) = found.version() else {
        return refuse("The newest release has no version.");
    };

    if channel == Channel::Preview
        && current_channel != channel
        && !confirm_preview(fetch, around, version, current_channel)?
    {
        return Ok("Left as is.\n".to_owned());
    }

    let here = look(fetch, around).await?;
    let is_current = current_release == Some(version);
    let is_behind = here.service.as_ref().is_some_and(|(_, _, state)| {
        // The service goes on with what it was started from.
        Service::running_folder(state)
            .is_some_and(|runs| Some(&runs) != installed.as_ref().map(|(folder, _)| folder))
    });
    if is_current && !is_behind {
        let name = channel.name();
        // Without a process there is nothing to be behind, and nothing to reach.
        if let Some((service, _, state)) = &here.service
            && !state.is_up()
        {
            return Ok(format!(
                "talia {version} is installed already ({name}), and its background service is not \
                 running: `{}` says why, and `{}` starts it.\n{}",
                service.command("service status"),
                service.command("service restart"),
                here.note
            ));
        }
        let what = match here.service {
            Some(_) => "talia and its background service are",
            None => "talia is",
        };
        return Ok(format!(
            "{what} already on {version} ({name}).\n{}",
            here.note
        ));
    }
    if !fetch.allow_downgrade {
        let Some(current_release) = current_release else {
            return refuse(format!(
                "What is installed is not a release ({}), so whether {version} is older cannot be \
                 told. Pass --allow-downgrade to install it anyway.",
                one_line(current)
            ));
        };
        let newest = match own_release {
            Some(own) if release::compare(own, current_release).is_gt() => own,
            _ => current_release,
        };
        if release::compare(version, newest).is_lt() {
            return refuse(format!(
                "talia {version} is older than the installed {newest}. Pass --allow-downgrade to \
                 install it anyway."
            ));
        }
    }

    let label = match channel {
        Channel::Stable => String::new(),
        _ => format!(" ({})", channel.name()),
    };
    if is_current {
        progress.heading(
            &format!(
                "The background service is still running the version before {version}{label}."
            ),
            "",
        );
    } else {
        let before = current_release.map_or_else(|| one_line(current), str::to_owned);
        progress.heading("Updating talia", &format!("{before} → {version}{label}"));
    }
    if found.prerelease && !is_current {
        (around.progress)(&format!("  GitHub marks {version} as a pre-release."));
    }
    if here.service.is_some() {
        confirm_restart(fetch, around)?;
    }
    if is_current && let (Some((service, ..)), Some((folder, _))) = (&here.service, &installed) {
        return service.update(folder).await;
    }

    // From here on Ctrl+C has to take the folder away.
    let interrupted = (around.interrupted)();
    let underway = Underway::default();
    let install = async {
        let staging = Staging::new(around)?;
        let package = fetched(
            around, &github, &found, version, platform, &staging, progress,
        )
        .await
        .map_err(|unfit| unfit.why)?;
        install(
            around, &here, &package, version, progress, &staging, &underway,
        )
        .await
    };
    tokio::select! {
        biased;
        done = install => done,
        () = interrupted => refuse(if underway.begun.get() {
            stopped(around, &here, version, &underway)
        } else {
            "Stopped. Nothing was changed.".to_owned()
        }),
    }
}

/// What to say when it was stopped after the first change.
fn stopped(around: &Around, here: &Here<'_>, version: &str, underway: &Underway) -> String {
    // Once it is installed, this is said as `service update` says it.
    if let Some((service, ..)) = &here.service
        && (underway.installed.borrow().is_some() || underway.going_back.get())
    {
        return service.stopped(underway);
    }
    let before = underway.before.borrow();
    let (how, back) = match &here.service {
        Some((service, ..)) => (
            format!(
                ", `{}` how it runs, and `{}` starts that one",
                around.command("service status"),
                around.command("service restart")
            ),
            before.as_ref().map(|before| service.back_to(before)),
        ),
        None => (
            String::new(),
            before.as_ref().map(|before| back_to(around, before)),
        ),
    };
    let back = back.map_or_else(String::new, |back| {
        format!(" To go back to the version before: `{back}`.")
    });
    format!(
        "Stopped while {version} was being installed, and nothing goes back by itself. `{}` says \
         what is installed now{how}.{back}",
        around.command("--version")
    )
}

/// The command that makes `folder` the installed version again where there is no
/// service.
pub(crate) fn back_to(around: &Around, folder: &Path) -> String {
    let app = around.home.join(crate::APP);
    format!(
        "ln -sfn {} {}",
        shown(&around.home, folder),
        shown(&around.home, &app)
    )
}

/// Why there is no newest release.
pub(crate) struct Missing {
    pub why: Refused,
    /// GitHub has given its list, and none of the channel is in it.
    pub is_none: bool,
}

/// The newest release of the channel, or why there is none.
pub(crate) async fn newest(
    fetch: &Fetch,
    around: &Around,
    github: &GitHub,
    channel: Channel,
) -> Result<Release, Missing> {
    let mut drafts = Vec::new();
    let mut others: Vec<(Channel, String)> = Vec::new();
    let mut any = false;
    // A short page first, as GitHub sends every file and note of a release.
    let recent = if channel == Channel::Nightly { 5 } else { 20 };
    let first = u32::from(channel == Channel::Preview);
    for page in first..=PAGES {
        let (count, page) = match page {
            0 => (recent, 1),
            page => (PAGE, page),
        };
        let releases = github.releases(count, page).await;
        let releases = releases.map_err(|error| Missing {
            why: listing(fetch, around, &error),
            is_none: false,
        })?;
        let include_drafts = channel == Channel::Preview && github.has_token();
        if let Some(found) = release::newest(&releases, channel, include_drafts) {
            return Ok(found.clone());
        }
        if releases.is_empty() {
            break;
        }
        any = true;
        for release in &releases {
            let Some(version) = release.version() else {
                continue;
            };
            let other = (Channel::of(version), version.to_owned());
            if release.draft {
                drafts.push(version.to_owned());
            } else if others.iter().all(|(channel, _)| *channel != other.0) {
                others.push(other);
            }
        }
    }
    let mut why = match (any, channel, github.has_token()) {
        (false, _, false) => format!(
            "There is no release of talia yet (https://github.com/{REPOSITORY}/releases). If there \
             is one behind auth, run `{}`.",
            fetch.with_token(around)
        ),
        (false, ..) => {
            format!("There is no release of talia yet (https://github.com/{REPOSITORY}/releases).")
        }
        (true, Channel::Preview, false) => format!(
            "No published preview release was found. If it's behind auth, run `{}`.",
            fetch.with_token(around)
        ),
        (true, Channel::Preview, true) => format!(
            "No preview release was found. Make sure your GitHub token has access to {REPOSITORY}."
        ),
        (true, ..) => format!("No published {} release was found.", channel.name()),
    };
    if let Some(draft) = drafts.first() {
        why.push_str(&format!(
            " {draft} is a draft, which its makers have not published yet."
        ));
    }
    for (channel, version) in others {
        why.push_str(&format!(
            " There is {version} on another channel: `{}`.",
            fetch.command(&format!(" --channel {}", channel.name()), around)
        ));
    }
    Err(Missing {
        why: Refused(why),
        is_none: true,
    })
}

/// Why there is no list, for a person.
fn listing(fetch: &Fetch, around: &Around, error: &Failure) -> Refused {
    let has_token = fetch.token.is_some();
    Refused(match error {
        Failure::Limited { until } => limited(fetch, around, *until),
        Failure::Status {
            status: 401 | 403, ..
        } if has_token => "GitHub rejected the provided token while listing talia releases. Check \
             `--github-token` (or GH_TOKEN / GITHUB_TOKEN)."
            .to_owned(),
        Failure::Status { status: 404, .. } if has_token => format!(
            "GitHub shows no repository {REPOSITORY} to this token. Make sure it has access to it."
        ),
        Failure::Status { status: 404, .. } => format!(
            "GitHub shows no repository {REPOSITORY}: it is private, or gone. If you have access \
             to it, run `{}`.",
            fetch.with_token(around)
        ),
        Failure::Slow { .. } => "Timed out listing talia releases.".to_owned(),
        Failure::Shape => "The talia release index had an unexpected shape.".to_owned(),
        error => format!("Could not list talia releases: {error}."),
    })
}

fn limited(fetch: &Fetch, around: &Around, until: Option<i64>) -> String {
    let minutes = until.map(|until| {
        let left = until.saturating_sub(around.clock.now_millis()).max(0);
        left / 60_000 + 1
    });
    let when = match minutes {
        Some(1) => "Try again in a minute".to_owned(),
        Some(minutes) => format!("Try again in {minutes} minutes"),
        None => "Try again later".to_owned(),
    };
    let token = match fetch.token {
        Some(_) => String::new(),
        None => format!(
            ", or with a token, which may ask more: `{}`",
            fetch.with_token(around)
        ),
    };
    format!("GitHub takes no more requests from this address for now. {when}{token}.")
}

fn confirm_preview(
    fetch: &Fetch,
    around: &Around,
    version: &str,
    current: Channel,
) -> Result<bool, Refused> {
    let current = current.name();
    let back = fetch.command(&format!(" --channel {current} --allow-downgrade"), around);
    (around.progress)(&format!(
        "talia {version} is a preview build.\n  Preview builds are cut by maintainers from \
         unreleased branches to exercise the release\n  pipeline. They can be broken, receive no \
         fixes, and are never offered as updates; you\n  will have to switch back to {current} \
         yourself with `{back}`."
    ));
    match (around.ask)("Install the preview build anyway?", false) {
        Answer::Said(yes) => Ok(yes),
        Answer::Left => Ok(false),
        Answer::Nobody => refuse(
            "Refusing to install a preview build without confirmation. Run this from a terminal to \
             confirm, or pass --channel preview from an interactive shell.",
        ),
    }
}

/// Upstream goes on without a restart when the answer is no. Here the next
/// start, maybe after a crash at night, would be the new version's first one,
/// with nobody there who goes back when it fails.
fn confirm_restart(fetch: &Fetch, around: &Around) -> Result<(), Refused> {
    (around.progress)(
        "  A background service is installed for this home. Restarting it interrupts anything \
         running in it: agent turns, terminals, remote clients.",
    );
    if fetch.yes {
        return Ok(());
    }
    let question = "Restart the background service once the download is verified?";
    match (around.ask)(question, true) {
        Answer::Said(true) => Ok(()),
        Answer::Said(false) | Answer::Left => refuse("Nothing was changed."),
        Answer::Nobody => refuse(
            "Not a terminal, so nothing was changed. Rerun with --yes to update and restart it now.",
        ),
    }
}

/// Whether talia is a service here, and refuses what could not be updated
/// before anything is fetched.
async fn look<'a>(fetch: &Fetch, around: &'a Around) -> Result<Here<'a>, Refused> {
    let usual = || around.home.join(".talia");
    let mut here = Here {
        service: None,
        note: String::new(),
        base_dir: fetch.base_dir.clone().unwrap_or_else(usual),
    };
    match Manager::reach(around).await {
        // No service can run, but one can be installed that somebody else
        // reaches: it is not to be changed from here.
        Err(why) if manager::usual_unit(around).exists() => return Err(why.why),
        Err(_) => {}
        Ok(manager) => {
            let service = Service::new(around, manager).await;
            if let Some(program) = service.of_another_home() {
                here.note = format!(
                    "The background service runs {} and was left unchanged.\n",
                    program.display()
                );
            } else if service.installed()?.is_some() {
                let options = service.may_update()?;
                if let Some(named) = &fetch.base_dir
                    && *named != options.base_dir
                {
                    return refuse(format!(
                        "The service has its data in {}, not in {}. Run this without --base-dir.",
                        options.base_dir.display(),
                        named.display()
                    ));
                }
                command::check_installed(around, &options.base_dir)?;
                check_web_app(around, &options)?;
                let state = service.manager.state().await?;
                here.base_dir.clone_from(&options.base_dir);
                if around.has_folder() {
                    service.check_folder().await?;
                }
                here.service = Some((service, options, state));
                return Ok(here);
            }
        }
    }
    command::check_installed(around, &here.base_dir)?;
    check_folder(around)?;
    Ok(here)
}

/// Without a service: refuses to move a folder that something runs from.
fn check_folder(around: &Around) -> Result<(), Refused> {
    if !around.has_folder() {
        return Ok(());
    }
    let folder = around.home.join(crate::APP);
    match command::users_of(around, &[folder]).first() {
        Some(user) => Err(command::in_use(user)),
        None => Ok(()),
    }
}

/// A download has only the usual web app.
pub(crate) fn check_web_app(around: &Around, options: &Install) -> Result<(), Refused> {
    let app = around.home.join(crate::APP);
    let inside = options.static_dir.as_ref();
    let inside = inside.and_then(|folder| folder.strip_prefix(&app).ok());
    let Some(inside) = inside.filter(|inside| *inside != Path::new("web")) else {
        return Ok(());
    };
    let name = inside.file_name().unwrap_or_default().to_string_lossy();
    let beside = around.home.join(format!(".local/share/talia-{name}"));
    let served = shown(&around.home, &app.join(inside));
    let to = shown(&around.home, &beside);
    let mut moved = options.clone();
    moved.static_dir = Some(beside);
    let install = around.command(&format!("service install{}", around.words(&moved)));
    refuse(format!(
        "The service serves the web app in {served}, and a release has no {}. Keep it beside the \
         versions, where updates leave it, and update again:\n\n    mkdir -p {to} && cp -R \
         {served}/. {to}\n    {install}\n\nNothing was changed.",
        inside.display()
    ))
}

/// What tells the files of a release apart from those of the same version that
/// were uploaded again.
pub(crate) fn mark(release: &Release) -> String {
    let digests = release.assets.iter().filter_map(|it| it.digest.as_deref());
    let mut all: Vec<&str> = digests.collect();
    all.sort_unstable();
    format!(
        "{} {}",
        release.version().unwrap_or_default(),
        all.join(" ")
    )
}

/// The one file of the release with this name.
fn asset<'a>(release: &'a Release, name: &str, limit: u64) -> Result<&'a Asset, String> {
    let mut named = release.assets.iter().filter(|asset| asset.name == name);
    let asset = match (named.next(), named.next()) {
        (Some(asset), None) => asset,
        (Some(_), Some(_)) => return Err(format!("its release has more than one {name}")),
        // A version is out some minutes before its servers are.
        (None, _) => {
            return Err(format!(
                "its release has no {name}, which may still be on its way: try again in a few \
                 minutes"
            ));
        }
    };
    if asset
        .state
        .as_deref()
        .is_some_and(|state| state != "uploaded")
    {
        return Err(format!("{name} is still being uploaded"));
    }
    if asset.size == 0 || asset.size > limit {
        return Err(format!(
            "{name} has {} bytes, and at most {limit} are expected",
            asset.size
        ));
    }
    if asset.digest.is_none() {
        return Err(format!(
            "GitHub's list has no digest for {name}, which it has for every file"
        ));
    }
    Ok(asset)
}

/// Compares with GitHub's own digest.
fn check_githubs(asset: &Asset, digest: &str) -> Result<(), String> {
    let theirs = asset.digest.as_deref().unwrap_or("nothing");
    if theirs.strip_prefix("sha256:") == Some(digest) {
        return Ok(());
    }
    Err(format!(
        "{} is not the file that GitHub has: its SHA-256 is {digest}, and GitHub's list says {theirs}",
        asset.name
    ))
}

/// The one digest that `SHA256SUMS` has for `name`.
fn expected(sums: &str, name: &str) -> Result<String, String> {
    let mut named = release::checksums(sums)
        .into_iter()
        .filter(|(file, _)| file == name);
    match (named.next(), named.next()) {
        (Some((_, digest)), None) => Ok(digest),
        _ => Err(format!(
            "{CHECKSUMS} of its release does not name {name} once"
        )),
    }
}

/// Why a release was not fetched.
pub(crate) struct Unfit {
    pub why: Refused,
    /// It is the release's fault: another try gets the same.
    pub for_good: bool,
    /// The release came out a moment ago, and its files for this machine are still
    /// being put there.
    pub comes: bool,
}

impl From<Refused> for Unfit {
    fn from(why: Refused) -> Self {
        Self {
            why,
            for_good: false,
            comes: false,
        }
    }
}

impl From<Unfit> for Refused {
    fn from(unfit: Unfit) -> Self {
        unfit.why
    }
}

/// How long after a release came out a file that it lacks may be on its way: the
/// servers are put beside the Mac app (`version.yml`, `add`).
const YOUNG: i64 = 15 * 60 * 1000;

fn is_young(around: &Around, release: &Release) -> bool {
    let at = release.published_at.as_deref().and_then(DateTimeUtc::parse);
    at.is_some_and(|at| around.clock.now_millis() - at.millis() < YOUNG)
}

/// Fetches, checks and unpacks the package of `release` for `platform`.
pub(crate) async fn fetched(
    around: &Around,
    github: &GitHub,
    release: &Release,
    version: &str,
    platform: &str,
    staging: &Staging,
    progress: &mut Progress,
) -> Result<PathBuf, Unfit> {
    let sentence = |why: String| {
        Refused(format!(
            "talia {version} was not installed: {why}. Nothing was changed."
        ))
    };
    let wrong = |why: String| Unfit {
        why: sentence(why),
        for_good: true,
        comes: false,
    };
    let broken = |error: std::io::Error| Unfit {
        // What it holds, or this machine's disk.
        for_good: error.kind() == std::io::ErrorKind::InvalidData,
        why: sentence(format!("the download could not be used: {error}")),
        comes: false,
    };
    let reached = |error: Failure| match error {
        Failure::Status {
            host,
            status: 401 | 403,
        } if github.has_token() && host == "api.github.com" => Refused(
            "GitHub rejected the provided token while downloading talia. Check `--github-token` \
             (or GH_TOKEN / GITHUB_TOKEN)."
                .to_owned(),
        ),
        Failure::Limited { until } => {
            let minutes = until.map(|until| (until - around.clock.now_millis()) / 60_000 + 1);
            let when = minutes.filter(|minutes| *minutes > 0);
            let when = when.map_or("later".to_owned(), |minutes| format!("in {minutes} min"));
            sentence(format!(
                "GitHub takes no more requests from this address, try again {when}"
            ))
        }
        error => sentence(error.to_string()),
    };
    let failed = |error: Failure| Unfit::from(reached(error));
    let top = format!("talia-{platform}");
    let name = format!("{top}.tar.gz");
    let is_there = |name: &str| {
        let is_whole = |it: &Asset| it.state.as_deref().is_none_or(|state| state == "uploaded");
        { release.assets.iter() }.any(|it| it.name == name && is_whole(it))
    };
    let lacks = |why: String| Unfit {
        comes: !(is_there(&name) && is_there(CHECKSUMS)) && is_young(around, release),
        ..wrong(why)
    };
    let archive = asset(release, &name, DOWNLOAD_LIMIT).map_err(lacks)?;
    let sums = asset(release, CHECKSUMS, CHECKSUMS_LIMIT).map_err(lacks)?;

    // The download, what is in it, and the copy that the installer makes of that:
    // the installed version says how large the next one is.
    let installed = around.installed_folder();
    let installed = installed.map_or(0, |folder| crate::update::bytes_in(&folder));
    let needs = installed
        .max(archive.size)
        .saturating_mul(2)
        .saturating_add(archive.size);
    // Room can come: this says nothing of the release.
    staging
        .check_room(needs)
        .map_err(|why| Unfit::from(sentence(why)))?;

    progress.download(0, archive.size);
    let mut file = tempfile::tempfile().map_err(broken)?;
    let listed = github.download(sums, &mut file, |_| {}).await;
    listed.map_err(|error| Unfit {
        // The list of sums is replaced by one that has more lines.
        comes: matches!(error, Failure::Status { status: 404, .. }) && is_young(around, release),
        ..failed(error)
    })?;
    let (mut file, digest) = staging.hash(file).await.map_err(broken)?;
    check_githubs(sums, &digest).map_err(wrong)?;
    let digest_named = {
        use std::io::{Read as _, Seek as _};
        let mut text = Vec::new();
        file.rewind()
            .and_then(|()| file.read_to_end(&mut text))
            .map_err(broken)?;
        expected(&String::from_utf8_lossy(&text), &name).map_err(wrong)?
    };

    let mut file = staging.archive().map_err(broken)?;
    let total = archive.size;
    let received = |received| progress.download(received, total);
    github
        .download(archive, &mut file, received)
        .await
        .map_err(failed)?;
    progress.stage(Stage::Verify);
    let (file, digest) = staging.hash(file).await.map_err(broken)?;
    if digest != digest_named {
        return Err(wrong(format!(
            "{name} is not the file of the release: its SHA-256 is {digest}, and {CHECKSUMS} says \
             {digest_named}"
        )));
    }
    check_githubs(archive, &digest).map_err(wrong)?;

    progress.stage(Stage::Extract);
    let package = staging
        .unpack(file, &top, staging::LIMITS)
        .await
        .map_err(broken)?;
    progress.stage(Stage::Validate);
    staging::check(&package, version, platform).map_err(wrong)?;
    progress.finish();
    Ok(package)
}

/// What to do about a server that no service manager runs: it is somebody's own,
/// or the one that the Mac app brings and starts, which an update does not touch.
fn still_running(
    origin: &str,
    pid: u32,
    program: Option<&Path>,
    version: &str,
    start: &str,
) -> String {
    let interrupts = "interrupts anything running in it: agent turns, terminals, remote clients.\n";
    let folder = program.and_then(Path::parent);
    let app = folder
        .filter(|folder| folder.ends_with("Contents/MacOS"))
        .and_then(|folder| folder.parent()?.parent())
        .filter(|app| app.extension().is_some_and(|extension| extension == "app"));
    match app {
        Some(app) => format!(
            "The server inside {} is still running at {origin} (pid {pid}), and this has not \
             changed it. To have {version} there too, quit that app and replace it with the one of \
             that release: it does not update itself.\nQuitting it {interrupts}",
            app.display()
        ),
        None => format!(
            "A server started by hand is still running at {origin} (pid {pid}). Stop it and start \
             it again to pick up {version}: {start}\nStopping it {interrupts}"
        ),
    }
}

/// Hands the package over: to the service's update, or without a service to
/// `scripts/install` alone.
async fn install(
    around: &Around,
    here: &Here<'_>,
    package: &Path,
    version: &str,
    progress: &mut Progress,
    staging: &Staging,
    underway: &Underway,
) -> Result<String, Refused> {
    let lock = &staging.lock;
    if let Some((service, ..)) = &here.service {
        return service.update_under(lock, package, underway).await;
    }
    around.check_database(&here.base_dir, package).await?;
    check_folder(around)?;
    command::check_installed(around, &here.base_dir)?;
    let installer = around.installer().await?;
    underway.begun.set(true);
    if around.has_folder() {
        around.settle(&here.base_dir, lock)?;
    }
    let before = around.installed_folder();
    underway.before.replace(before.clone());
    (around.progress)("Installing the package ...");
    let told = installer.take(package, lock, false).await?;
    progress.success(&format!("Installed talia {version}"));

    let folder = folder_option(&around.home, &here.base_dir);
    let start = around.command(&format!("serve{folder}"));
    let mut said = format!("Start it: {start}\n");
    if let Some(running) = server::running(&here.base_dir)? {
        let program = server::program_of(running.pid);
        let (origin, pid) = (&running.origin, running.pid);
        said = still_running(origin, pid, program.as_deref(), version, &start);
    }
    if let Some(before) = before.filter(|before| around.installed_folder().as_ref() != Some(before))
    {
        said.push_str(&format!(
            "  Before:   {}\nTo go back: stop talia, run this, and start it again:\n    {}\nIf \
             {version} has changed the database by then, the one from before belongs back too: see \
             \"How to go back\" in docs/running.md.\n",
            around.version_in(&before),
            back_to(around, &before)
        ));
    }
    let is_elsewhere = |program: &PathBuf| {
        let below = |folder: &str| {
            let folder = around.home.join(folder).canonicalize();
            folder.is_ok_and(|folder| program.starts_with(folder))
        };
        !below(crate::APP) && !below(command::APPS)
    };
    if let Some(folder) = around.program_file.as_ref().filter(|it| is_elsewhere(it))
        && let Some(folder) = folder.parent()
    {
        said.push_str(&format!(
            "The talia in {} is another one and stays as it is.\n",
            folder.display()
        ));
    }
    said.push_str(&here.note);
    said.push_str(&told);
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_of_the_mac_app_is_told_apart() {
        let said = |program: &str| {
            let origin = "http://127.0.0.1:4773";
            still_running(origin, 7, Some(Path::new(program)), "0.2.0", "talia serve")
        };
        let inside = said("/Applications/talia.app/Contents/MacOS/talia");
        assert!(
            inside.starts_with("The server inside /Applications/talia.app is still running"),
            "{inside}"
        );
        assert!(!inside.contains("talia serve"), "{inside}");
        let own = said("/home/a/.local/share/talia-apps/1111111/talia");
        assert!(own.starts_with("A server started by hand"), "{own}");
    }
}
