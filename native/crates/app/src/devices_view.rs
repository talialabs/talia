//! Devices in the panel, as the web app's `components/device`: the setup, the list, and one
//! device's screen with its buttons. The frame around a screen is flat.

use rune::{
    Cursor, Drag, El, Icon, Ime, Key, KeyEvent, Mods, Phase, PhysicalInput, SurfaceFit, Tx, col,
    el, icon, row, text,
};
use rune_kit::{Menu, MenuItem};
use talia_native_client::devices::input::{self, Held, Key as Press, Touch};
use talia_native_client::devices::words;
use talia_native_client::devices::{
    Configure, Device, Host, HostKind, Platform, Service, Status, Target,
};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::devices::{DeviceTab, FLOAT_OVER, Live, MenuOf};
use crate::app::right::Surface;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::{devices_tools_view, icons, pane_view, settings_page};

/// The element of a device's screen, which has the keyboard.
pub const SCREEN: &str = "device-screen";
const RAIL: f32 = 48.0;
const PAD: f32 = 12.0;

pub fn view(look: &Look, main: &Main, tab: Option<&DeviceTab>, can_save: bool) -> El {
    let mut layer = Vec::new();
    let content = content(look, main, tab, can_save, &mut layer);
    // The setup shows them inside itself.
    let updates = main.devices.service.as_ref();
    let updates = updates.filter(|service| service.onboarded && service.status != Status::Disabled);
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .children(updates.map(|service| {
            col()
                .w_full()
                .gap(8.0)
                .children(host_updates(look, main, service))
        }))
        .child(content)
        .children(layer)
}

fn content(
    look: &Look,
    main: &Main,
    tab: Option<&DeviceTab>,
    can_save: bool,
    layer: &mut Vec<El>,
) -> El {
    let Some(service) = &main.devices.service else {
        return loading_step(look, "Devices", &[], "Finding devices…", 1);
    };
    if !service.onboarded || service.status == Status::Disabled {
        return setup(look, main, service);
    }
    let thread = main.thread_id().unwrap_or_default();
    let open = tab.and_then(|tab| {
        let session = service.session(thread, &tab.target)?;
        service.device(&session.target())
    });
    if let Some(device) = open {
        return workspace(look, main, service, device, can_save, layer);
    }
    let pending = main.devices.pending.as_ref();
    let pending = pending.filter(|one| one.thread == thread);
    if let Some(pending) = pending {
        let device = &pending.device;
        let host = service.host(&device.host);
        let host = host.map_or("Device host", |host| host.label.as_str());
        let words = if device.booted {
            "Opening device…"
        } else {
            "Starting device…"
        };
        return loading_step(look, &device.name, &[host, &device.version], words, 1);
    }
    let (_, busy) = service.readiness();
    if busy {
        let words = match (service.status, &service.detail) {
            (Status::Installing, Some(detail)) => detail,
            (Status::Installing, None) => "Installing device support…",
            _ => "Finding devices…",
        };
        return loading_step(look, "Devices", &[], words, 1);
    }
    list(look, main, service, layer)
}

fn muted(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(SMALL).color(look.muted).wrap()
}

fn strong(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TITLE).color(look.text).wrap()
}

fn small(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

fn centred(children: Vec<El>) -> El {
    col()
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .center()
        .gap(6.0)
        .px(24.0)
        .children(children)
}

pub(crate) fn loading(look: &Look, name: &str, lines: &[&str], words: &str) -> El {
    centred(waiting(look, name, lines, words))
        .key("device-loading")
        .role("status")
}

/// [`loading`] with the two marks of how far it is: opening the device is step 1, connecting its
/// video is step 2.
fn loading_step(look: &Look, name: &str, lines: &[&str], words: &str, step: u8) -> El {
    let mark = |done: bool| {
        let color = if done {
            look.text.alpha(0.6)
        } else {
            look.text.alpha(0.12)
        };
        el().grow(1.0).h(4.0).radius(2.0).fill(color)
    };
    let said = if step == 1 {
        "Step 1 of 2: open device"
    } else {
        "Step 2 of 2: connect video"
    };
    let marks = row()
        .key("device-step")
        .role("status")
        .label(said)
        .w(96.0)
        .gap(4.0)
        .child(mark(true))
        .child(mark(step > 1));
    let mut children = waiting(look, name, lines, words);
    children.push(marks);
    centred(children).key("device-loading").role("status")
}

fn waiting(look: &Look, name: &str, lines: &[&str], words: &str) -> Vec<El> {
    let lines = lines.iter().map(|line| small(look, *line));
    let mut children = vec![
        icon(&icons::PHONE, 24.0).color(look.muted),
        strong(look, name),
    ];
    children.extend(lines);
    children.push(muted(look, words));
    children
}

fn button(
    look: &Look,
    words: &'static str,
    variant: Variant,
    disabled: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Compact)
        .disabled(disabled)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

/// A button that is a sign.
pub(crate) fn sign(
    look: &Look,
    key: &'static str,
    name: &str,
    picture: &'static Icon,
    disabled: bool,
    press: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let one = el()
        .key(key)
        .role("button")
        .label(name)
        .help(name)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .child(icon(picture, 16.0).color(look.muted));
    if disabled {
        return one.aria_disabled(true).opacity(0.4);
    }
    one.focusable(true).hover_fill(look.hover).on_press(press)
}

/// A line that says what went wrong, with a button that puts it away.
fn alert(look: &Look, words: &str, key: &'static str, press: impl Fn(&mut Main) + 'static) -> El {
    let close = sign(look, key, "Dismiss device error", &icons::CLOSE, false, {
        move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        }
    });
    row()
        .key(format!("{key}-line"))
        .role("alert")
        .label(words.to_owned())
        .w_full()
        .gap(8.0)
        .px(12.0)
        .py(4.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(
            text(words.to_owned())
                .font(TINY)
                .color(look.failed)
                .wrap()
                .grow(1.0),
        )
        .child(close)
}

// The setup, before anything is shown.

/// The hosts whose tools are being installed or started, or failed to (`DeviceHostUpdates`).
fn host_updates(look: &Look, main: &Main, service: &Service) -> Vec<El> {
    let mut boxes = Vec::new();
    if service.status == Status::Disabled {
        return boxes;
    }
    for host in &service.hosts {
        let Some(state) = service.host_states.get(&host.id) else {
            continue;
        };
        let (failed, words) = match state.status {
            Status::Failed => (true, "Device support could not start."),
            Status::Installing => (false, "Installing device tools…"),
            Status::Starting => (false, "Starting device tools…"),
            _ => continue,
        };
        let words = state.detail.clone().unwrap_or_else(|| words.to_owned());
        let again = (failed && service.offers.host_retry).then(|| {
            let id = host.id.clone();
            let mine = main.devices.retrying.as_ref() == Some(&host.id);
            button(
                look,
                if mine { "Retrying…" } else { "Retry" },
                Variant::Secondary,
                main.devices.retrying.is_some(),
                move |main| main.retry_device_host(&id),
            )
            .key(format!("device-host-retry:{}", host.id))
        });
        boxes.push(
            row()
                .key(format!("device-host-update:{}", host.id))
                .role(if failed { "alert" } else { "status" })
                .label(format!("{}: {words}", host.label))
                .w_full()
                .gap(12.0)
                .px(12.0)
                .py(8.0)
                .items_center()
                .radius(8.0)
                .fill(look.card)
                .border(1.0, look.edge)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(strong(look, host.label.clone()))
                        .child(muted(look, words))
                        .children(failed.then(|| {
                            muted(
                                look,
                                "Check the host connection and network access, then retry. Your \
                                 device settings are saved.",
                            )
                        })),
                )
                .children(again),
        );
    }
    boxes
}

fn setup(look: &Look, main: &Main, service: &Service) -> El {
    let step = main.devices.step.min(2);
    let enabled = service.status != Status::Disabled;
    let (ready, busy) = service.readiness();
    let waiting = main.devices.configuring;
    let locked = busy || waiting.is_some();
    let steps = ["Device hub", "Simulators", "Agent access"];
    let steps = (0..3u8).zip(steps).map(|(number, name)| {
        let here = number == step;
        let one = el()
            .key(format!("device-step:{name}"))
            .role("tab")
            .label(name)
            .a11y_selected(here)
            .px(8.0)
            .py(4.0)
            .radius(7.0)
            .child(
                text(name)
                    .font(SMALL_MEDIUM)
                    .color(if here { look.text } else { look.muted }),
            );
        if number > step || locked {
            return one.aria_disabled(true);
        }
        one.focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.devices.step = number;
                }
            })
    });
    let local_missing = service.hosts.iter().any(|host| {
        host.kind == HostKind::Local && !host.platforms.iter().any(|one| one.available)
    });
    let mut body = host_updates(look, main, service);
    if step == 0 {
        body.push(strong(look, "Enable the device hub"));
        let switch = switch(look, "Enable device hub", enabled, locked, move |main| {
            main.configure_devices(Configure::Enabled(!enabled));
        });
        body.push(explained(
            look,
            "Enable this environment to open simulators and emulators, whether they run here or on \
             a remote device host.",
            switch,
        ));
        let pending = matches!(waiting, Some(Configure::Enabled(_))) || busy;
        if pending {
            let words = match service.status {
                Status::Installing => "Installing device hub…",
                Status::Starting => "Starting device hub…",
                _ => "Updating device hub…",
            };
            body.push(small(look, words).role("status"));
        } else if ready {
            body.push(small(look, "Device hub is ready.").role("status"));
        }
    }
    if step == 1 || (step == 0 && enabled && local_missing) {
        body.push(strong(look, "Check simulator support"));
        for platform in [Platform::Ios, Platform::Android] {
            let (fine, words) = words::platform_status(service, platform);
            let mark = if fine { &icons::CHECK } else { &icons::ERROR };
            let colour = if fine { look.done } else { look.muted };
            body.push(
                row()
                    .label(format!("{}: {words}", platform.name()))
                    .role("group")
                    .gap(8.0)
                    .px(12.0)
                    .py(8.0)
                    .radius(10.0)
                    .fill(look.panel)
                    .child(icon(mark, 16.0).color(colour))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(strong(look, platform.name()))
                            .child(small(look, words)),
                    ),
            );
        }
        body.extend(diagnostics(look, service));
        body.push(small(
            look,
            "You can use either platform. Fixing a missing platform does not block the other one.",
        ));
        let checking = main.devices.checking;
        let words = if checking {
            "Checking…"
        } else {
            "Check again"
        };
        let check = button(
            look,
            words,
            Variant::Secondary,
            !enabled || locked || checking,
            Main::refresh_devices,
        );
        body.push(
            row()
                .key("device-checking")
                .child(check.key("device-check")),
        );
    }
    if step == 2 {
        body.push(strong(look, "Allow agent control"));
        let on = service.agent_access;
        let switch = switch(
            look,
            "Allow agents to control devices",
            on,
            !enabled || locked,
            move |main| main.configure_devices(Configure::AgentAccess(!on)),
        );
        body.push(explained(
            look,
            "Allow new agent sessions in this environment to start and control local and remote \
             devices, with required tools set up automatically.",
            switch,
        ));
        if matches!(waiting, Some(Configure::AgentAccess(_))) {
            let words = match service.status {
                Status::Installing => "Installing agent tools…",
                Status::Starting => "Starting agent tools…",
                _ => "Updating agent access…",
            };
            body.push(small(look, words).role("status"));
        } else if on && ready && service.hosts.iter().any(|host| host.agent_tools) {
            body.push(small(look, "Agent tools are ready.").role("status"));
        }
        body.push(small(
            look,
            "Leave this off to keep manual device controls without giving agents access.",
        ));
    }
    if service.status == Status::Failed
        && let Some(detail) = &service.detail
    {
        body.push(
            text(detail.clone())
                .font(TINY)
                .color(look.failed)
                .wrap()
                .role("alert")
                .label(detail.clone()),
        );
    }
    let back = (step > 0).then(|| {
        button(look, "Back", Variant::Secondary, locked, move |main| {
            main.devices.step = step - 1;
        })
        .key("device-back")
    });
    let next = if step < 2 {
        button(
            look,
            "Continue",
            Variant::Default,
            !ready || waiting.is_some(),
            move |main| main.devices.step = step + 1,
        )
    } else {
        let saving = waiting == Some(Configure::Done);
        let words = if saving { "Saving…" } else { "Done" };
        button(
            look,
            words,
            Variant::Default,
            !ready || waiting.is_some(),
            |main| main.configure_devices(Configure::Done),
        )
    };
    let error = main.device_error().map(|error| {
        alert(
            look,
            error,
            "device-error-close",
            Main::dismiss_device_error,
        )
    });
    col()
        .key("device-setup")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .px(16.0)
        .py(16.0)
        .items_center()
        .children(error)
        .child(
            col()
                // A key, as for all below that follows a part that is only sometimes there.
                .key("device-setup-page")
                .w_full()
                .max_w(520.0)
                .gap(14.0)
                .child(
                    col()
                        .items_center()
                        .gap(6.0)
                        .child(icon(&icons::PHONE, 24.0).color(look.muted))
                        .child(strong(look, "Set up devices"))
                        .child(muted(
                            look,
                            "Review what runs on this environment before using simulators and \
                             emulators.",
                        ))
                        .child(row().gap(4.0).children(steps)),
                )
                .child(
                    col()
                        .gap(10.0)
                        .px(16.0)
                        .py(16.0)
                        .radius(values::CARD)
                        .fill(look.card)
                        .border(1.0, look.edge)
                        .children(body),
                )
                .child(
                    row()
                        .justify_end()
                        .gap(8.0)
                        .children(back)
                        .child(next.key("device-next")),
                ),
        )
}

fn switch(
    look: &Look,
    name: &'static str,
    on: bool,
    disabled: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    let switch = settings_page::switch(look, on)
        .key(format!("device-switch:{name}"))
        .label(name);
    if disabled {
        return switch.aria_disabled(true).opacity(0.5);
    }
    switch.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            press(main);
        }
    })
}

fn explained(look: &Look, words: &str, control: El) -> El {
    row()
        .gap(16.0)
        .items_start()
        .child(muted(look, words).grow(1.0).min_w(0.0))
        .child(control)
}

fn diagnostics(look: &Look, service: &Service) -> Vec<El> {
    service
        .hosts
        .iter()
        .filter_map(|host| {
            let state = service.host_states.get(&host.id)?;
            let detail = state.detail.as_ref()?;
            (state.status == Status::Ready)
                .then(|| small(look, format!("{}: {detail}", host.label)).role("status"))
        })
        .collect()
}

// The list.

fn list(look: &Look, main: &Main, service: &Service, layer: &mut Vec<El>) -> El {
    let shown = service.shown_host(main.devices.host.as_deref());
    let groups = service.groups(shown.map(|host| host.id.as_str()));
    let (ready, busy) = service.readiness();
    let mut children = notices(look, main, service);
    let on = main.device().on(FLOAT_OVER);
    let float = switch(look, "Float over chat", on, false, move |main| {
        main.change_preference(FLOAT_OVER, |_| (!on).into());
    });
    children.push(
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .children(shown.map(|shown| hosts(look, main, service, shown, layer)))
            .child(el().grow(1.0))
            .child(small(look, "Float over chat"))
            .child(float),
    );
    if groups.is_empty() {
        let failed = service.status == Status::Failed;
        let (title, words) = if failed {
            let detail = service.detail.clone();
            let detail = detail.unwrap_or_else(|| "The device hub failed to start.".to_owned());
            ("Device hub didn't start", detail)
        } else {
            (
                "No devices found",
                "No simulators or emulators were found on this environment.".to_owned(),
            )
        };
        let mark = if failed {
            &icons::WARNING
        } else {
            &icons::PHONE
        };
        let refresh = (!busy).then(|| {
            button(
                look,
                "Refresh devices",
                Variant::Secondary,
                false,
                Main::refresh_devices,
            )
            .key("device-refresh")
        });
        children.push(
            col()
                .key("device-none")
                .role("status")
                .label(title)
                .items_center()
                .gap(8.0)
                .py(24.0)
                .child(icon(mark, 24.0).color(look.muted))
                .child(strong(look, title))
                .child(muted(look, words))
                .children(refresh),
        );
    } else if ready {
        for (platform, devices) in &groups {
            let physical = devices.iter().any(|device| device.physical);
            let label = match (platform, physical) {
                (Platform::Ios, true) => "iOS Devices",
                (Platform::Android, true) => "Android Devices",
                (Platform::Ios, false) => "iOS Simulators",
                (Platform::Android, false) => "Android Emulators",
            };
            let pool = shown.is_some_and(|host| host.kind == HostKind::Simlock);
            let rows = devices.iter().map(|device| entry(look, main, device, pool));
            children.push(
                col()
                    .key(format!("device-group:{label}"))
                    .gap(4.0)
                    .child(text(label).font(TINY).color(look.section))
                    .child(
                        col()
                            .radius(values::ROW_CARD)
                            .fill(look.card)
                            .border(1.0, look.edge)
                            .children(rows),
                    ),
            );
        }
    }
    if ready && let Some(shown) = shown {
        children.extend(note(look, main, service, shown));
    }
    if !busy && !groups.is_empty() {
        let stoppable: Vec<Target> = (groups.iter())
            .flat_map(|(_, devices)| devices.iter())
            .filter(|device| device.booted && !device.physical)
            .map(|device| device.target())
            .collect();
        let refresh = button(
            look,
            "Refresh devices",
            Variant::Ghost,
            false,
            Main::refresh_devices,
        );
        let all = (!stoppable.is_empty()).then(|| {
            let done = stoppable
                .iter()
                .all(|one| main.devices.stopping.contains(one));
            button(
                look,
                "Stop all devices",
                Variant::Secondary,
                done,
                move |main| main.stop_devices(&stoppable),
            )
            .key("device-stop-all")
        });
        children.push(
            // By key: notices and groups come and go above it.
            row()
                .key("device-actions")
                .gap(8.0)
                .child(refresh.key("device-refresh"))
                .children(all),
        );
    }
    col()
        .key("device-list")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .px(16.0)
        .py(14.0)
        .items_center()
        .child(col().w_full().max_w(560.0).gap(14.0).children(children))
}

/// What happened, over the list.
fn notices(look: &Look, main: &Main, service: &Service) -> Vec<El> {
    let mut notices = Vec::new();
    for host in &service.hosts {
        let Some(state) = service.host_states.get(&host.id) else {
            continue;
        };
        let own = service.detail.as_ref();
        let own = own.filter(|_| host.kind == HostKind::Local);
        let detail = state.detail.as_ref().or(own);
        let Some(detail) = detail.filter(|_| state.status == Status::Ready) else {
            continue;
        };
        let title = words::discovery_warning(&host.label, &state.incomplete);
        let cause = format!("{}\u{0}{title}\u{0}{detail}", host.id);
        if main.devices.dismissed.contains(&cause) {
            continue;
        }
        let retry = (!state.incomplete.is_empty()).then(|| {
            let words = if main.devices.checking {
                "Retrying…"
            } else {
                "Retry"
            };
            button(
                look,
                words,
                Variant::Ghost,
                main.devices.checking,
                Main::refresh_devices,
            )
            .key(format!("device-retry:{}", host.id))
            .label(format!("Retry device discovery on {}", host.label))
        });
        let close = el()
            .key(format!("device-warning-close:{}", host.id))
            .role("button")
            .focusable(true)
            .label(format!("Dismiss device warning for {}", host.label))
            .size(24.0, 24.0)
            .center()
            .radius(6.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.devices.dismissed.insert(cause.clone());
                }
            })
            .child(icon(&icons::CLOSE, 12.0).color(look.muted));
        notices.push(
            col()
                .key(format!("device-notice:{}", host.id))
                .role("status")
                .label(title.clone())
                .gap(4.0)
                .px(12.0)
                .py(8.0)
                .radius(values::ROW_CARD)
                .border(1.0, look.waiting)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(icon(&icons::WARNING, 16.0).color(look.waiting))
                        .child(strong(look, title).grow(1.0).min_w(0.0))
                        .children(retry)
                        .child(close),
                )
                .child(small(look, detail.clone())),
        );
    }
    let thread = main.thread_id().unwrap_or_default();
    let booting: Vec<&str> = (service.booting.iter())
        .filter(|(one, _)| one == thread)
        .map(|(_, device)| device.name.as_str())
        .collect();
    if !booting.is_empty() {
        let words = format!("Starting {}… This can take a minute.", booting.join(", "));
        notices.push(small(look, words).role("status"));
    }
    if let Some(error) = main.device_error() {
        notices.push(alert(
            look,
            error,
            "device-error-close",
            Main::dismiss_device_error,
        ));
    }
    notices
}

/// The host whose devices are listed, with a list of the others where there are others.
fn hosts(look: &Look, main: &Main, service: &Service, shown: &Host, layer: &mut Vec<El>) -> El {
    let mark = match shown.kind {
        HostKind::Eas | HostKind::Simlock => &icons::CLOUD,
        HostKind::Local | HostKind::Ssh => &icons::PHONE,
    };
    let name = row()
        .gap(8.0)
        .h(30.0)
        .px(10.0)
        .items_center()
        .radius(8.0)
        .border(1.0, look.edge)
        .child(icon(mark, 14.0).color(look.muted))
        .child(
            text(shown.label.clone())
                .font(SMALL_MEDIUM)
                .color(look.text),
        );
    if service.hosts.len() < 2 {
        return row()
            .key("device-hosts")
            .child(name.role("group").label(shown.label.clone()));
    }
    let trigger = name
        .key("device-host")
        .role("button")
        .focusable(true)
        .label("Device host")
        .hover_fill(look.hover)
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted));
    let mut menu = Menu::new(pane_view::way_back(main, "device-host-menu"))
        .label("Device host")
        .trigger(trigger)
        .open(main.is_front() && main.devices.menu == Some(MenuOf::Host))
        .on_toggle(|app: &mut App| toggle(app, MenuOf::Host))
        .on_close(close_menu);
    for host in &service.hosts {
        let id = host.id.clone();
        menu = menu.item(
            MenuItem::new(host.label.clone())
                .key(format!("device-host:{}", host.id))
                .on_select(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.devices.host = Some(id.clone());
                        main.devices.menu = None;
                    }
                }),
        );
    }
    row()
        .key("device-hosts")
        .child(menu.build(&look.kit, layer))
}

fn toggle(app: &mut App, which: MenuOf) {
    if let Some(main) = app.main_mut() {
        main.devices.menu = (main.devices.menu != Some(which)).then_some(which);
    }
}

fn close_menu(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.devices.menu = None;
    }
}

/// One device of the list: the name opens it, the chip says whether it runs, and the button starts
/// or stops it.
fn entry(look: &Look, main: &Main, device: &Device, pool: bool) -> El {
    let target = device.target();
    let opening = main.devices.pending.as_ref().map(|one| one.device.target());
    let stopping = main.devices.stopping.contains(&target);
    let busy = opening.is_some() || stopping;
    let name = &device.name;
    let verb = if device.booted { "Open" } else { "Start" };
    let open = {
        let target = target.clone();
        move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_device(&target);
            }
        }
    };
    let mut title = row()
        .key(format!("device-name:{}", device.id))
        .role("button")
        .label(format!("{verb} {name}"))
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .child(icon(&icons::PHONE, 16.0).color(look.text))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(name.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .child(text(device.version.clone()).font(TINY).color(look.faint)),
        );
    title = if busy {
        title.aria_disabled(true)
    } else {
        title
            .focusable(true)
            .hover_fill(look.hover)
            .on_press(open.clone())
    };
    let state = match (device.physical, device.booted, pool) {
        (true, _, _) => "Connected",
        (false, true, _) => "Running",
        (false, false, true) => "Available",
        (false, false, false) => "Shut down",
    };
    let chip = text(state)
        .font(TINY)
        .color(if device.booted { look.done } else { look.muted });
    let opening_this = opening.as_ref() == Some(&target);
    let action = if opening_this {
        small(look, "Opening…")
    } else if !device.physical && device.booted {
        let words = if pool { "Return to pool" } else { "Stop" };
        let words = if stopping { "Stopping…" } else { words };
        button(look, words, Variant::Secondary, stopping, move |main| {
            main.stop_devices(std::slice::from_ref(&target));
        })
        .key(format!("device-stop:{}", device.id))
        .label(if pool {
            format!("Return to pool {name}")
        } else {
            format!("Stop {name}")
        })
    } else {
        let (words, label) = match (device.physical, pool) {
            (true, _) => ("Open", format!("Open {name}")),
            (false, true) => ("Lease", format!("Lease {name}")),
            (false, false) => ("Boot", format!("Boot {name}")),
        };
        button(look, words, Variant::Secondary, busy, move |main| {
            main.open_device(&target);
        })
        .key(format!("device-boot:{}", device.id))
        .label(label)
    };
    row()
        .key(format!("device-row:{}", device.id))
        .px(14.0)
        .py(8.0)
        .gap(12.0)
        .items_center()
        .child(title)
        .child(chip)
        .child(action)
}

/// What the host can run, under the list.
fn note(look: &Look, main: &Main, service: &Service, host: &Host) -> Option<El> {
    let note = words::availability(service, host);
    let cause = format!("{}\n{}", note.title, note.details);
    if note.available && main.devices.dismissed_note == cause {
        return None;
    }
    let close = note.available.then(|| {
        el().key("device-note-close")
            .role("button")
            .focusable(true)
            .label("Dismiss device availability")
            .help("Dismiss device availability")
            .size(24.0, 24.0)
            .center()
            .radius(6.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.devices.dismissed_note.clone_from(&cause);
                }
            })
            .child(icon(&icons::CLOSE, 12.0).color(look.muted))
    });
    let (mark, colour) = if note.available {
        (&icons::INFO, look.muted)
    } else {
        (&icons::WARNING, look.waiting)
    };
    let details = (!note.details.is_empty()).then(|| small(look, note.details.clone()));
    Some(
        row()
            .key("device-note")
            .role("status")
            .label(note.title.clone())
            .gap(8.0)
            .px(12.0)
            .py(10.0)
            .radius(values::ROW_CARD)
            .border(1.0, look.edge)
            .child(icon(mark, 16.0).color(colour))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(strong(look, note.title))
                    .children(details),
            )
            .children(close),
    )
}

// One device.

fn workspace(
    look: &Look,
    main: &Main,
    service: &Service,
    device: &Device,
    can_save: bool,
    layer: &mut Vec<El>,
) -> El {
    let host = service.host(&device.host);
    let kind = host.map_or(HostKind::Local, |host| host.kind);
    let host = host.map_or("Device host", |host| host.label.as_str());
    let live = main.device.live.as_ref();
    let live = live.filter(|live| live.target == device.target());
    let error = main.device_error().map(|error| {
        alert(
            look,
            error,
            "device-error-close",
            Main::dismiss_device_error,
        )
    });
    let saved = main.devices.saved.as_ref().map(|file| {
        small(look, format!("Screenshot saved to {}", file.display()))
            .role("status")
            .label("Screenshot saved")
            .px(12.0)
            .py(4.0)
    });
    col()
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .children(error)
        .children(saved)
        .children(devices_tools_view::error(look, main))
        // By key: the notices come above it.
        .child(
            row()
                .key("device-workspace")
                .grow(1.0)
                .w_full()
                .min_h(0.0)
                .child(stage(look, main, device, host, live))
                .child(rail(look, main, device, kind, live, can_save, layer))
                .on_layout_tx(devices_tools_view::measured)
                .children(devices_tools_view::panel(
                    look, main, service, device, layer,
                )),
        )
}

/// The room of the screen, and the screen in it.
fn stage(look: &Look, main: &Main, device: &Device, host: &str, live: Option<&Live>) -> El {
    let room = el()
        .key("device-stage")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .center()
        .clip_rounded(0.0)
        .on_layout_tx(|app: &mut App, rect: [f32; 4], _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.device.room = (rect[2], rect[3]);
            }
        });
    let shown = live.and_then(|live| Some((live, live.size?)));
    let Some((live, size)) = shown else {
        let failed = live.and_then(|live| live.error.as_deref());
        let words = failed.unwrap_or("Connecting video…");
        let again = failed.is_some().then(|| reconnect(look));
        let lines = [host, &device.version];
        return room.child(match failed {
            Some(_) => loading(look, &device.name, &lines, words).children(again),
            None => loading_step(look, &device.name, &lines, words, 2),
        });
    };
    let (wide, high) = fitted(main.device.room, size);
    let screen = screen(main, device.platform, live, (wide, high))
        .radius(18.0)
        .border(4.0, look.text.alpha(0.85))
        .clip_rounded(18.0);
    let lost = live.lost.as_ref().filter(|_| !live.input);
    let lost = lost.map(|detail| format!("Input disconnected ({detail}), reconnecting…"));
    let over = |words: String, extra: Option<El>| {
        // From the lower edge up: in a narrow panel the words take more than a line.
        col()
            .key("device-says")
            .role("status")
            .label(words.clone())
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(8.0)
            .pb(8.0)
            .justify_end()
            .items_center()
            .child(
                row()
                    .max_w_full()
                    .px(8.0)
                    .py(4.0)
                    .gap(8.0)
                    .items_center()
                    .radius(8.0)
                    .fill(look.raised)
                    .child(small(look, words).min_w(0.0).shrink())
                    .children(extra.map(|extra| extra.shrink_by(0.0))),
            )
    };
    let composing = main.device.composing.as_deref();
    let composing = composing.map(|words| over(format!("Composing: {words}"), None));
    let slow = live.slow.as_deref();
    let slow = slow.map(|why| format!("One picture a second: {why}."));
    let frames = devices_tools_view::overlay(look, main, wide - 8.0, high - 8.0);
    room.child(screen.children(frames))
        .children(composing)
        .children(match (&live.error, lost, slow) {
            (Some(error), ..) => Some(over(error.clone(), Some(reconnect(look)))),
            (None, Some(lost), _) => Some(over(lost, None)),
            (None, None, Some(slow)) => Some(over(slow, Some(reconnect(look)))),
            (None, None, None) => None,
        })
}

/// The device's picture, which takes the pointer and the keys: in the panel and floating.
pub(crate) fn screen(main: &Main, platform: Platform, live: &Live, (wide, high): (f32, f32)) -> El {
    let name = match platform {
        Platform::Ios => "iOS Simulator screen",
        Platform::Android => "Android Emulator screen",
    };
    el().key(SCREEN)
        .role("application")
        .label(name)
        .focusable(true)
        .size(wide, high)
        .cursor(Cursor::Default)
        .on_drag(|app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            let phase = match drag.phase {
                Phase::Down => {
                    if let Some(main) = app.main() {
                        tx.focus_in(main.pane_key(), SCREEN, false);
                    }
                    Touch::Begin
                }
                Phase::Move => Touch::Move,
                Phase::Up => Touch::End,
            };
            if drag.w <= 0.0 || drag.h <= 0.0 {
                return;
            }
            let at = (f64::from(drag.x / drag.w), f64::from(drag.y / drag.h));
            if let Some(main) = app.main_mut() {
                main.device_touch(phase, at);
            }
        })
        .on_key(typed)
        .on_physical_input(dead)
        .on_focus_change(|app: &mut App, typing: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.device_focus(typing);
            }
        })
        // Where an input method composes: an emulator takes any text, a simulator key places only.
        .children(
            (main.device.typing && platform == Platform::Android)
                .then(|| el().size(1.0, 18.0).ime_cursor()),
        )
        .child(
            el().w_full()
                .h_full()
                .pixels_fit(&live.picture, SurfaceFit::Fit),
        )
}

fn reconnect(look: &Look) -> El {
    button(
        look,
        "Reconnect",
        Variant::Secondary,
        false,
        Main::reconnect_device,
    )
    .key("device-reconnect")
}

/// The largest rectangle of the picture's shape that the room has, less its edge.
fn fitted(room: (f32, f32), size: (u32, u32)) -> (f32, f32) {
    #[expect(clippy::cast_precision_loss, reason = "a screen's pixels")]
    let aspect = size.0.max(1) as f32 / size.1.max(1) as f32;
    // Before the room is measured.
    let width = if room.0 > 0.0 { room.0 } else { 360.0 };
    let height = if room.1 > 0.0 { room.1 } else { 640.0 };
    let (width, height) = ((width - 2.0 * PAD).max(1.0), (height - 2.0 * PAD).max(1.0));
    if height * aspect <= width {
        (height * aspect, height)
    } else {
        (width, width / aspect)
    }
}

/// A key on the screen goes to the device.
fn typed(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let mods = event.mods;
    if event.is_command('v') || mods.shift && event.key == Key::Insert {
        let pane = main.pane();
        tx.read_clipboard(move |app: &mut App, content, _| {
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.device_paste(content.text());
                }
            });
        });
        return true;
    }
    let held = held(mods, tx);
    let code = tx.physical_key().map(|code| web_code(&format!("{code:?}")));
    let key = match &event.key {
        Key::Text(text) => Press::Text(text.clone()),
        // A letter typed with ⌘ or Control.
        Key::Command(letter) => Press::Text(letter.to_string()),
        Key::Enter => Press::Enter,
        Key::Escape => Press::Escape,
        Key::Backspace => Press::Backspace,
        Key::Delete => Press::Delete,
        Key::Tab => Press::Tab,
        Key::Up => Press::Up,
        Key::Down => Press::Down,
        Key::Left => Press::Left,
        Key::Right => Press::Right,
        Key::Home => Press::Home,
        Key::End => Press::End,
        Key::PageUp => Press::PageUp,
        Key::PageDown => Press::PageDown,
        _ => return false,
    };
    main.device_key(&key, code.as_deref(), held)
}

/// Which modifiers are down, as the web app's `sendKey` reads them off the event.
fn held(mods: Mods, tx: &Tx) -> Held {
    let mac = cfg!(target_os = "macos");
    // Off macOS Rune reports Control as `cmd` too.
    Held {
        control: mods.ctrl || !mac && mods.cmd,
        shift: mods.shift,
        alt: mods.alt,
        meta: mods.logo || mac && mods.cmd,
        alt_graph: tx.key_modifier_state().alt_graph(),
    }
}

/// Rune's name of a key's place, as the web's `KeyboardEvent.code` has it.
fn web_code(code: &str) -> String {
    // Rune's name for the Super keys is not the web's.
    code.replace("Super", "Meta")
}

/// A dead key gives no key event, only its place: a simulator hears that.
fn dead(app: &mut App, event: &PhysicalInput, tx: &mut Tx) -> bool {
    let PhysicalInput::Key {
        key,
        mods,
        pressed: true,
        repeat: false,
        text: None,
        ..
    } = event
    else {
        return false;
    };
    let held = held(*mods, tx);
    if held.control || held.meta {
        return false;
    }
    let code = web_code(&format!("{key:?}"));
    app.main_mut()
        .is_some_and(|main| main.device_dead_key(&code, held))
}

/// What an input method composes while an emulator's screen has the keyboard.
pub(crate) fn composed(app: &mut App, ime: &Ime, tx: &mut Tx) -> bool {
    if tx.focused() != Some(SCREEN) {
        return false;
    }
    app.main_mut().is_some_and(|main| main.device_composed(ime))
}

/// The buttons beside the screen.
fn rail(
    look: &Look,
    main: &Main,
    device: &Device,
    kind: HostKind,
    live: Option<&Live>,
    can_save: bool,
    layer: &mut Vec<El>,
) -> El {
    let deaf = !live.is_some_and(|live| live.input);
    let press = |which: input::Button| {
        move |app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.device_button(which, now);
            }
        }
    };
    let mut buttons = vec![sign(
        look,
        "device:home",
        "Home",
        &icons::HOUSE,
        deaf,
        press(input::Button::Home),
    )];
    if device.platform == Platform::Android {
        buttons.push(sign(
            look,
            "device:back",
            "Back",
            &icons::CHEVRON_LEFT,
            deaf,
            press(input::Button::Back),
        ));
        buttons.push(sign(
            look,
            "device:recents",
            "Recents",
            &icons::SQUARE,
            deaf,
            press(input::Button::Recents),
        ));
        if kind.runs_commands() {
            buttons.push(devices_tools_view::turn(look, main, layer));
        }
    } else if kind != HostKind::Simlock {
        buttons.push(sign(
            look,
            "device:rotate",
            "Rotate device",
            &icons::TURN,
            deaf,
            |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.rotate_device();
                }
            },
        ));
    }
    buttons.extend(devices_tools_view::rail(look, main, kind, layer));
    if kind != HostKind::Simlock {
        let saving = live.is_some_and(|live| live.saving);
        let name = if saving {
            "Capturing screenshot"
        } else {
            "Save screenshot"
        };
        buttons.push(sign(
            look,
            "device:screenshot",
            name,
            &icons::CAMERA,
            saving || !live.is_some_and(|live| live.size.is_some()),
            |app: &mut App, _: &mut Tx| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    main.save_device_screenshot(now);
                }
            },
        ));
    }
    let time = main.device_recording_time();
    let seen = live.is_some_and(|live| live.size.is_some());
    if time.is_some() || seen && can_save {
        let (name, sign_of) = match &time {
            Some(time) => (format!("Stop recording ({time})"), &icons::STOP),
            None => ("Record screen".to_owned(), &icons::CIRCLE),
        };
        buttons.push(sign(
            look,
            "device:record",
            &name,
            sign_of,
            false,
            |app: &mut App, _: &mut Tx| app.toggle_device_recording(),
        ));
    }
    buttons.push(more(look, main, kind, layer));
    col()
        .w(RAIL)
        .h_full()
        .center()
        .child(
            col()
                .role("toolbar")
                .label("Device controls")
                .gap(4.0)
                .padding(6.0)
                .radius(24.0)
                .fill(look.card)
                .border(1.0, look.edge)
                .children(buttons),
        )
        .children(crate::devices_fold_view::rail(look, main))
}

pub(crate) fn trigger(
    look: &Look,
    key: &'static str,
    name: &'static str,
    picture: &'static Icon,
) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(picture, 16.0).color(look.muted))
}

fn more(look: &Look, main: &Main, kind: HostKind, layer: &mut Vec<El>) -> El {
    let off = if kind == HostKind::Simlock {
        "Return device to the pool"
    } else {
        "Power off device"
    };
    Menu::new(pane_view::way_back(main, "device-more-menu"))
        .label("More device actions")
        .trigger(trigger(
            look,
            "device:more",
            "More device actions",
            &icons::DOTS,
        ))
        .open(main.is_front() && main.devices.menu == Some(MenuOf::More))
        .on_toggle(|app: &mut App| toggle(app, MenuOf::More))
        .on_close(close_menu)
        .item(
            MenuItem::new("Float device over chat")
                .key("device-float")
                .icon(&icons::PIP)
                .on_select(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.devices.menu = None;
                        if let Some(Surface::Device(Some(tab))) = main.surface() {
                            let tab = tab.clone();
                            main.float_device(tab);
                        }
                    }
                }),
        )
        .item(
            MenuItem::new("Close device panel")
                .key("device-close")
                .icon(&icons::CLOSE)
                .on_select(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.devices.menu = None;
                        if let Some(id) = main.surface().map(crate::app::right::Surface::id) {
                            main.close_surface(&id);
                        }
                    }
                }),
        )
        .separator()
        .item(
            MenuItem::new(off)
                .key("device-power-off")
                .icon(&icons::POWER)
                .danger(true)
                .on_select(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.devices.menu = None;
                        main.power_off_device();
                    }
                }),
        )
        .build(&look.kit, layer)
}
