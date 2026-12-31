//! Settings, Devices: the two switches, the sources of devices with how each stands, and the
//! dialog that adds or edits a host reached over SSH.

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{ButtonVariant, TextInput};
use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::device_settings::{
    self as hosts, Standing, Tested, Tone, outdated, shown_version,
};
use talia_native_client::device_settings_clouds::{self as clouds, Kind};
use talia_native_client::devices::{Availability, LOCAL_HOST, Service, Status};
use talia_native_client::preferences;
use talia_native_parts::values;

use crate::app::device_settings::{Editor, Tool, Working};
use crate::app::device_settings_machines::{Check, Listed, Outcome};
use crate::app::{App, Main};
use crate::device_settings_clouds_view;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::preferences_view::{around, differs, listed, marked, only_here, switch_of};
use crate::settings_page::{card, heading};
use crate::sign_in_view::{alert, button, over_window, words};
use crate::tools_view::{about, managed};

fn environment(main: &Main) -> String {
    let label = &main.server_config().value()["environment"]["label"];
    label.as_str().unwrap_or("this server").to_owned()
}

fn title_of(id: &str, or: &'static str) -> &'static str {
    preferences::item(id).map_or(or, |item| item.title.as_str())
}

fn small(look: &Look, words_: impl Into<String>) -> El {
    text(words_.into()).font(TINY).color(look.muted).wrap()
}

pub(crate) fn page(look: &Look, main: &Main) -> El {
    let section = col().key("devices-page").gap(10.0);
    if !main.server_config().loaded() {
        return section.child(words(
            look,
            "Connect an environment to set up its simulators and emulators.",
        ));
    }
    let service = main.devices.service.as_ref();
    let rows = vec![
        marked(look, main, "device-hub", switched(look, main, Tool::Hub)),
        marked(
            look,
            main,
            "agent-device-access",
            switched(look, main, Tool::Agent),
        ),
    ];
    let add = button(
        look,
        "device-add",
        "Add machine over SSH",
        ButtonVariant::Neutral,
        !editable(main),
        |main| main.edit_device_host(None),
    );
    let add = managed(add, main.device_lock(hosts::HOSTS).as_deref());
    // In a narrow window the buttons go under the heading: none is pushed out of reach.
    let head = row()
        .min_h(28.0)
        .flex_wrap()
        .gap(8.0)
        .items_center()
        .child(heading(look, title_of("device-sources", "Device sources")).grow(1.0))
        .child(add)
        .children(device_settings_clouds_view::adds(look, main));
    let mut sources = vec![local_row(look, main)];
    let hosts = main.listed_device_hosts();
    sources.extend(hosts.iter().map(|one| ssh_row(look, main, one)));
    sources.extend(device_settings_clouds_view::rows(look, main));
    section
        .child(heading(look, "Devices"))
        .child(card(look, rows).key("devices-switches"))
        .children(service.and_then(|service| setting_up(look, main, service)))
        .children(refusing(main).map(|words_| small(look, words_).key("devices-read-only")))
        .child(marked(look, main, "device-sources", head))
        .children(only_here(
            look,
            main,
            "Local simulators, tool versions and hosts of Expo and Simlock are those of",
        ))
        .child(card(look, sources).key("devices-source-list"))
}

fn editable(main: &Main) -> bool {
    editable_of(main, hosts::HOSTS)
}

/// Whether the list this setting holds can be changed now.
pub(crate) fn editable_of(main: &Main, key: &str) -> bool {
    main.changes_devices() && main.device_lock(key).is_none() && !main.device_settings.writing
}

/// Why the page offers no change.
fn refusing(main: &Main) -> Option<String> {
    let locks = [
        Tool::Hub.setting(),
        Tool::Agent.setting(),
        hosts::HOSTS,
        Kind::Eas.setting(),
        Kind::Simlock.setting(),
    ];
    let locked = locks.iter().find_map(|key| main.device_lock(key));
    let session = (!main.changes_devices()).then(|| {
        let server = environment(main);
        if main.device_settings_answered() {
            format!("This connection cannot change settings on {server}.")
        } else if matches!(main.view.connection, Connection::Connected { .. }) {
            format!("Checking what this connection may change on {server}.")
        } else {
            format!("Waiting for {server}. Nothing can be changed until it answers.")
        }
    });
    session.or(locked)
}

fn local_tools(main: &Main, tool: Tool) -> Option<&Value> {
    let service = main.devices.service.as_ref()?;
    let versions = &service.host(LOCAL_HOST)?.versions;
    versions.get(tool.wire())
}

/// One of the two switches, with the versions of its tool.
fn switched(look: &Look, main: &Main, tool: Tool) -> El {
    let key = tool.setting();
    let (id, fallback, said) = match tool {
        Tool::Hub => (
            "device-hub",
            "Use devices",
            "Open simulators and emulators in the Device panel.",
        ),
        Tool::Agent => (
            "agent-device-access",
            "Agents can use devices",
            "New agent sessions can open and drive these devices.",
        ),
    };
    let name = title_of(id, fallback);
    let on = match tool {
        Tool::Hub => main.device_hub_on(),
        Tool::Agent => main.agent_device_access(),
    };
    let service = main.devices.service.as_ref();
    let busy = service.is_some_and(|service| service.readiness().1);
    let waiting = main.device_settings.switching;
    let off = !main.changes_devices()
        || service.is_none()
        || busy
        || waiting.is_some()
        || (tool == Tool::Agent && !main.device_hub_on() && !main.is_mixed(Tool::Hub.setting()));
    let lock = main.device_lock(key);
    let (control, on) = switch_of(look, main, key, on);
    let mut control = control.key(format!("{id}-switch")).label(name);
    if off || lock.is_some() {
        control = control.aria_disabled(true).opacity(0.5);
    } else {
        control = control.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.switch_devices(tool, !on);
            }
        });
    }
    let control = managed(control, lock.as_deref());
    let versions = local_tools(main, tool);
    let version = match versions {
        Some(of) => {
            shown_version(of).map_or_else(|| "Not installed".to_owned(), |one| format!("v{one}"))
        }
        None => "Version unknown".to_owned(),
    };
    let prefix = match tool {
        Tool::Hub => "Hub",
        Tool::Agent => "agent-device",
    };
    let open = main.device_settings.details == Some(tool);
    let toggle = row()
        .key(format!("{id}-version"))
        .role("button")
        .focusable(true)
        .label(format!("{}: {version}. Show details", tool.name()))
        .checked(open)
        .radius(5.0)
        .hover_fill(look.hover)
        .child(small(look, format!("{prefix}: {version}")))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_tool_versions(tool);
            }
        });
    let naming = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .items_start()
        .child(text(name).font(TITLE).color(look.text))
        .child(about(look, said))
        .child(toggle)
        .children(differs(look, main, key))
        .children(open.then(|| details(look, main, tool, versions)));
    let waiting = (waiting == Some(tool)).then(|| small(look, "Saving…"));
    row()
        .px(16.0)
        .py(14.0)
        .gap(16.0)
        .items_center()
        .child(naming)
        .children(waiting)
        .child(control)
}

fn details(look: &Look, main: &Main, tool: Tool, versions: Option<&Value>) -> El {
    let line = |name: &str, value: String| small(look, format!("{name}: {value}"));
    let mut all = col()
        .key(format!("{}-versions", tool.wire()))
        .gap(3.0)
        .items_start();
    match versions {
        Some(of) => {
            let text = |key: &str| of[key].as_str().map(str::to_owned);
            let installed: Vec<&str> = (of["installedVersions"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect();
            let installed = if installed.is_empty() {
                "None".to_owned()
            } else {
                installed.join(", ")
            };
            all = all
                .child(line(
                    "Running",
                    text("runningVersion").unwrap_or_else(|| "Not running".to_owned()),
                ))
                .child(line(
                    "Required",
                    text("requiredVersion").unwrap_or_default(),
                ))
                .child(line("Installed", installed));
        }
        None => all = all.child(small(look, "Versions have not been checked.")),
    }
    all = all.child(small(
        look,
        "Tools update automatically on this host when needed.",
    ));
    let service = main.devices.service.as_ref();
    let working = main.device_settings.working;
    let busy = working.is_some() || service.is_some_and(|service| service.readiness().1);
    let update =
        service.is_some_and(|service| service.offers.tool_update) && versions.is_some_and(outdated);
    let update = update.then(|| {
        let label = if working == Some(Working::Update(tool)) {
            "Updating…"
        } else {
            "Update"
        };
        button(
            look,
            &format!("{}-update", tool.wire()),
            label,
            ButtonVariant::Neutral,
            busy || !main.changes_devices(),
            move |main| main.update_device_tool(tool),
        )
    });
    let check = service.is_some_and(|service| service.offers.tool_inspection);
    let check = check.then(|| {
        let label = if working == Some(Working::Check) {
            "Checking…"
        } else {
            "Check versions"
        };
        button(
            look,
            &format!("{}-check", tool.wire()),
            label,
            ButtonVariant::Contrast,
            busy,
            Main::check_device_versions,
        )
    });
    let failed = main.device_settings.failed_update.as_ref();
    let failed = failed.filter(|(of, _)| *of == tool);
    all.child(row().gap(6.0).children(update).children(check))
        .children(failed.map(|(_, why)| alert(look, why)))
}

/// The server's own machine while its tools are being set up, or after that failed.
fn setting_up(look: &Look, main: &Main, service: &Service) -> Option<El> {
    let state = service.host_states.get(LOCAL_HOST);
    let status = state.map_or(service.status, |state| state.status);
    if !main.device_hub_on() || status == Status::Disabled {
        return None;
    }
    let installing = match status {
        Status::Installing => "Installing device tools…",
        Status::Starting => "Starting device tools…",
        Status::Failed => "Device support could not start.",
        _ => return None,
    };
    let label = service
        .host(LOCAL_HOST)
        .map_or("This machine", |host| host.label.as_str());
    let detail = state.and_then(|state| state.detail.as_deref());
    let failed = status == Status::Failed;
    let retry = (failed && service.offers.host_retry).then(|| {
        let waiting = main.device_settings.retrying.contains(LOCAL_HOST);
        let label_ = label.to_owned();
        button(
            look,
            "device-setup-retry",
            if waiting { "Retrying…" } else { "Retry" },
            ButtonVariant::Neutral,
            waiting || !main.changes_devices(),
            move |main| main.retry_saved_host(LOCAL_HOST, &label_),
        )
    });
    let advice = failed.then(|| {
        about(
            look,
            "Check the host connection and network access, then retry. Your device settings are \
             saved.",
        )
    });
    Some(
        col()
            .key("device-setup")
            .padding(14.0)
            .gap(6.0)
            .items_start()
            .radius(values::CARD)
            .border(1.0, look.line)
            .fill(look.raised)
            .child(text(label.to_owned()).font(TITLE).color(look.text))
            .child(about(look, detail.unwrap_or(installing)))
            .children(advice)
            .children(retry),
    )
}

/// Whether each platform can be shown from a host, with why not.
fn platforms(look: &Look, all: &[Availability]) -> El {
    let chips = all.iter().map(|one| {
        let name = one.platform.name();
        let (said, help) = if one.available {
            (name.to_owned(), format!("{name} available"))
        } else {
            let why = one
                .reason
                .as_deref()
                .unwrap_or("Not set up on this machine.");
            (format!("No {name}"), format!("{name} not available. {why}"))
        };
        row()
            .key(format!("platform-{}", one.platform.wire()))
            .px(7.0)
            .py(2.0)
            .radius(6.0)
            .border(1.0, look.line)
            .role("note")
            .label(help.clone())
            .help(help)
            .child(
                text(said)
                    .font(TINY)
                    .color(if one.available { look.text } else { look.muted }),
            )
    });
    row().gap(5.0).children(chips)
}

fn standing_words(look: &Look, standing: &Standing) -> El {
    let color = match standing.tone {
        Tone::Pending => look.muted,
        Tone::Warning | Tone::Error => look.failed,
    };
    let words_ = match &standing.detail {
        Some(detail) if standing.tone != Tone::Pending => {
            format!("{}. {detail}", standing.label)
        }
        _ => standing.label.to_owned(),
    };
    text(words_)
        .key("standing")
        .role("status")
        .font(TINY)
        .color(color)
        .wrap()
}

pub(crate) struct Source<'a> {
    pub key: String,
    pub name: &'a str,
    pub kind: Option<&'a str>,
    pub under: &'a str,
    pub platforms: Option<&'a [Availability]>,
    pub standing: Option<Standing>,
}

pub(crate) fn source(look: &Look, one: &Source<'_>, controls: Vec<El>) -> El {
    let badge = one.kind.map(|kind| {
        row()
            .px(6.0)
            .radius(values::BADGE)
            .border(1.0, look.line)
            .child(text(kind.to_owned()).font(TINY).color(look.muted))
    });
    let name = row()
        .gap(6.0)
        .items_center()
        .child(
            text(one.name.to_owned())
                .font(TITLE)
                .color(look.text)
                .wrap(),
        )
        .children(badge);
    let naming = col()
        .grow(1.0)
        .flex_basis(240.0)
        .min_w(0.0)
        .gap(3.0)
        .items_start()
        .child(name)
        .child(about(look, one.under))
        .children(
            one.standing
                .as_ref()
                .map(|standing| standing_words(look, standing)),
        )
        .children(one.platforms.map(|all| platforms(look, all)));
    let controls = (!controls.is_empty()).then(|| {
        row()
            .key("controls")
            .flex_wrap()
            .gap(6.0)
            .items_center()
            .children(controls)
    });
    // Where the words would be squeezed, the buttons go under them.
    row()
        .key(one.key.clone())
        .flex_wrap()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(naming)
        .children(controls)
}

/// How a source stands and what it offers, while devices are on.
pub(crate) fn seen<'a>(main: &'a Main, id: &str) -> (Option<Standing>, Option<&'a [Availability]>) {
    if !main.device_hub_on() {
        return (None, None);
    }
    let service = main.devices.service.as_ref();
    let platforms = service
        .and_then(|service| service.host(id))
        .map(|host| host.platforms.as_slice())
        .filter(|all| !all.is_empty());
    (hosts::standing(service, id), platforms)
}

fn local_row(look: &Look, main: &Main) -> El {
    let (standing, platforms) = seen(main, LOCAL_HOST);
    let refresh = standing
        .as_ref()
        .is_some_and(|standing| standing.tone == Tone::Error);
    let looking = main.device_settings.looking;
    let refresh = refresh.then(|| {
        button(
            look,
            "device-refresh",
            if looking { "Looking…" } else { "Refresh" },
            ButtonVariant::Neutral,
            looking,
            Main::look_for_devices,
        )
    });
    let one = Source {
        key: "device-source-local".to_owned(),
        name: title_of("device-platform-support", "Local simulators"),
        kind: None,
        under: "Simulators and emulators installed on this environment's machine.",
        platforms,
        standing,
    };
    let part = source(look, &one, refresh.into_iter().collect());
    around(look, main, "device-platform-support", part)
}

/// Its destination, and where it is if that is not everywhere.
fn under(one: &Listed) -> String {
    let target = &one.host.target;
    match &one.on[..] {
        [] => target.clone(),
        on => format!("{target} · only on {}", listed(on)),
    }
}

fn ssh_row(look: &Look, main: &Main, one: &Listed) -> El {
    let host = &one.host;
    // How it stands is known of the page's own server.
    let (mut standing, platforms) = if one.here {
        seen(main, &host.id)
    } else {
        (None, None)
    };
    let testing = main.testing_device_host(&one.key);
    let retrying = main.device_settings.retrying.contains(&host.id);
    let offers_retry = main
        .devices
        .service
        .as_ref()
        .is_some_and(|service| service.offers.host_retry);
    let failed = standing
        .as_ref()
        .is_some_and(|standing| standing.tone == Tone::Error);
    let retry = (failed && offers_retry && !testing).then(|| {
        if let Some(standing) = standing.as_mut() {
            standing.label = "Can't connect";
        }
        let (id, label) = (host.id.clone(), host.label.clone());
        button(
            look,
            &format!("device-retry-{}", one.key),
            if retrying { "Retrying…" } else { "Retry" },
            ButtonVariant::Neutral,
            retrying || !main.changes_devices(),
            move |main| main.retry_saved_host(&id, &label),
        )
    });
    if testing {
        standing = Some(Standing {
            tone: Tone::Pending,
            label: "Testing connection",
            detail: None,
        });
    }
    let off = !editable(main);
    let lock = main.device_lock(hosts::HOSTS);
    let id = one.key.clone();
    let edit = button(
        look,
        &format!("device-edit-{}", one.key),
        "Edit",
        ButtonVariant::Neutral,
        off,
        move |main| main.edit_device_host(Some(&id)),
    );
    let id = one.key.clone();
    let test = button(
        look,
        &format!("device-test-{}", one.key),
        "Test connection",
        ButtonVariant::Neutral,
        !main.changes_devices() || testing,
        move |main| main.check_device_host(&id),
    );
    let id = one.key.clone();
    let remove = button(
        look,
        &format!("device-remove-{}", one.key),
        "Remove",
        ButtonVariant::Neutral,
        off,
        move |main| main.ask_remove_device_host(&id),
    );
    let mut controls: Vec<El> = retry.into_iter().collect();
    controls.push(managed(edit, lock.as_deref()));
    controls.push(test);
    controls.push(managed(remove, lock.as_deref()));
    let under = under(one);
    let one = Source {
        key: format!("device-source-{}", one.key),
        name: &host.label,
        kind: Some("SSH"),
        under: &under,
        platforms,
        standing,
    };
    source(look, &one, controls)
}

/// Which field of the dialog an edit goes to.
#[derive(Clone, Copy)]
enum Of {
    Name,
    Target,
    Identity,
    Port,
}

fn edited(of: Of) -> impl Fn(&mut App) -> &mut TextEdit + 'static {
    move |app: &mut App| {
        app.field(move |main| {
            let editor = main.device_editor_mut()?;
            Some(match of {
                Of::Name => &mut editor.name,
                Of::Target => &mut editor.target,
                Of::Identity => &mut editor.identity,
                Of::Port => &mut editor.port,
            })
        })
    }
}

fn field(look: &Look, editor: &Editor, of: Of) -> El {
    let (edit, key, label, placeholder) = match of {
        Of::Name => (&editor.name, "device-name", "Name", "Mac mini"),
        Of::Target => (
            &editor.target,
            "device-target",
            "SSH target",
            "user@host or SSH alias",
        ),
        Of::Identity => (
            &editor.identity,
            "device-identity",
            "Identity file",
            "SSH config default",
        ),
        Of::Port => (&editor.port, "device-port", "Port", "Default"),
    };
    let input = TextInput::new(edit)
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .disabled(editor.saving)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_device_host();
            }
        })
        .on_edit(edited(of))
        .build(&look.kit)
        .key(key);
    let input = if matches!(of, Of::Name) {
        input.autofocus()
    } else {
        input
    };
    col()
        .key(format!("{key}-field"))
        .gap(5.0)
        .child(text(label).font(SMALL_MEDIUM).color(look.text))
        .child(input)
}

fn checked(look: &Look, check: &Check) -> El {
    let line = |words_: String| text(words_).font(SMALL.lh(18.0)).color(look.text).wrap();
    let shown = col().key("device-check-result").gap(4.0);
    match check {
        Check::Pending => shown,
        Check::Done(Tested::Local) => shown.child(line("Already available locally".to_owned())),
        Check::Done(Tested::Connected(all)) => {
            let each = all.iter().map(|one| {
                let state = if one.available {
                    "available"
                } else {
                    "unavailable"
                };
                let why = one.reason.as_ref().filter(|_| !one.available);
                let why = why.map_or(String::new(), |why| format!(" ({why})"));
                line(format!("{} {state}{why}", one.platform.name()))
            });
            shown.child(line("Connected".to_owned())).children(each)
        }
        Check::Failed(why) => shown.child(alert(look, &format!("Failed. {why}"))),
    }
}

/// What the check found on each of several servers.
fn checked_on(look: &Look, all: &[Outcome]) -> El {
    let rows = all.iter().map(|one| {
        let (state, under) = match &one.check {
            Check::Pending => ("Checking…", None),
            Check::Done(Tested::Local) => ("Already available locally", None),
            Check::Done(Tested::Connected(found)) => ("Connected", Some(platforms(look, found))),
            Check::Failed(why) => ("Failed", Some(alert(look, why))),
        };
        let failed = matches!(one.check, Check::Failed(_));
        let head = row()
            .gap(10.0)
            .child(
                text(one.name.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .wrap()
                    .grow(1.0),
            )
            .child(
                text(state)
                    .font(TINY)
                    .color(if failed { look.failed } else { look.muted }),
            );
        col().gap(4.0).child(head).children(under)
    });
    col().key("device-check-results").gap(8.0).children(rows)
}

fn editor_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let editor = main.device_editor()?;
    let title = if editor.edited.is_some() {
        "Edit device host"
    } else {
        "Add device host"
    };
    let checks = main.device_form_checks().unwrap_or_default();
    let pending = main.device_form_pending();
    let several = main.device_machines() > 1;
    let failed = checks
        .iter()
        .filter(|one| matches!(one.check, Check::Failed(_)));
    let summary = match failed.count() {
        _ if checks.is_empty() => "Check access before saving".to_owned(),
        _ if pending => "Checking environments…".to_owned(),
        0 => "Connection checks passed".to_owned(),
        _ if checks.len() == 1 => "The connection check failed".to_owned(),
        failed => format!("{failed} of {} failed", checks.len()),
    };
    let found = match checks {
        [] => None,
        [one] => Some(checked(look, &one.check)),
        all => Some(checked_on(look, all)),
    };
    let from = if several {
        format!("{} selected environments", main.device_machines())
    } else {
        environment(main)
    };
    let test = button(
        look,
        "device-check",
        "Test connection",
        ButtonVariant::Neutral,
        !main.changes_devices() || pending || editor.saving || editor.host().is_none(),
        Main::check_device_form,
    );
    let options = row()
        .key("device-options")
        .role("button")
        .focusable(true)
        .checked(editor.options)
        .radius(5.0)
        .hover_fill(look.hover)
        .child(text("SSH options").font(SMALL).color(look.muted))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_ssh_options();
            }
        });
    let more = editor.options.then(|| {
        col()
            .gap(8.0)
            .child(
                row()
                    .gap(10.0)
                    .child(field(look, editor, Of::Identity).grow(1.0).min_w(0.0))
                    .child(field(look, editor, Of::Port).w(110.0)),
            )
            .child(small(
                look,
                "Optional. Resolved separately on each environment.",
            ))
    });
    let gone = main
        .device_editor_gone()
        .then(|| alert(look, "This device host no longer exists."));
    let save = button(
        look,
        "device-save",
        if editor.saving {
            "Saving…"
        } else {
            "Save host"
        },
        ButtonVariant::Contrast,
        editor.saving || !main.can_save_device_host(),
        Main::save_device_host,
    );
    let content = col()
        .gap(12.0)
        .child(text(title).role("heading").font(TITLE).color(look.title))
        .child(words(
            look,
            format!("Connect from {from}. Hosts on the same machine are skipped."),
        ))
        .child(field(look, editor, Of::Name))
        .child(field(look, editor, Of::Target))
        .child(row().child(options))
        .children(more)
        .child(
            row()
                .key("device-check-line")
                .gap(10.0)
                .items_center()
                .child(small(look, summary).grow(1.0))
                .child(test),
        )
        .children(found)
        .children(gone)
        .child(
            row()
                .key("buttons")
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    "device-cancel",
                    "Cancel",
                    ButtonVariant::Neutral,
                    editor.saving,
                    Main::close_device_editor,
                ))
                .child(save),
        );
    Some(over_window(
        look,
        title,
        460.0_f32.min(window.0 - 32.0),
        Main::close_device_editor,
        content,
    ))
}

/// Asks before a host is removed. The button is a plain one, so the question is what guards it.
fn question(
    look: &Look,
    window: (f32, f32),
    (name, under): (&str, String),
    off: bool,
    keep: fn(&mut Main),
    remove: fn(&mut Main),
) -> El {
    let title = format!("Remove {name}?");
    let content = col()
        .gap(12.0)
        .child(
            text(title.clone())
                .role("heading")
                .font(TITLE)
                .color(look.title)
                .wrap(),
        )
        .child(words(look, under))
        .child(
            row()
                .key("buttons")
                .gap(8.0)
                .justify_end()
                .child(button(
                    look,
                    "device-remove-no",
                    "Cancel",
                    ButtonVariant::Neutral,
                    false,
                    keep,
                ))
                .child(button(
                    look,
                    "device-remove-yes",
                    "Remove",
                    ButtonVariant::Contrast,
                    off,
                    remove,
                )),
        );
    over_window(look, &title, 400.0_f32.min(window.0 - 32.0), keep, content)
}

fn remove_dialog(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    if let Some(row) = main.removing_device_host() {
        let host = &row.host;
        let off = !editable(main);
        return Some(question(
            look,
            window,
            (&host.label, under(&row)),
            off,
            Main::keep_device_host,
            Main::remove_device_host,
        ));
    }
    let (kind, host) = main.removing_cloud_host()?;
    let label = host["label"].as_str().unwrap_or_default();
    Some(question(
        look,
        window,
        (label, clouds::limits_words(kind, &host)),
        !editable_of(main, kind.setting()),
        Main::keep_cloud_host,
        Main::remove_cloud_host,
    ))
}

pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    let editor = editor_dialog(look, main, window);
    editor
        .into_iter()
        .chain(remove_dialog(look, main, window))
        .collect()
}
