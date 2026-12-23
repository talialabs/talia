//! What the panel says about hosts and platforms, in the web app's words
//! (`describeHostAvailability` in `DevicePanel.tsx`, `platformSetupStatus` in `DeviceSetup.tsx`).

use super::{Host, HostKind, Platform, Service, Status};

/// The box under the list: what a host can run, and why not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// Something can run: the box can be put away.
    pub available: bool,
    pub title: String,
    pub details: String,
}

#[must_use]
pub fn availability(service: &Service, host: &Host) -> Note {
    let of = |wanted| host.platforms.iter().find(|one| one.platform == wanted);
    let available: Vec<Platform> = (host.platforms.iter())
        .filter(|one| one.available)
        .map(|one| one.platform)
        .collect();
    let label = &host.label;
    if host.kind == HostKind::Simlock {
        let mut details = vec!["Returning a device to the pool wipes it.".to_owned()];
        for one in &host.platforms {
            let reason = one.reason.clone().filter(|_| !one.available);
            if let Some(reason) = reason.filter(|reason| !details.contains(reason)) {
                details.push(reason);
            }
        }
        return Note {
            available: !available.is_empty(),
            title: format!("{label} leases devices from a Simlock pool."),
            details: details.join(" "),
        };
    }
    let eas = host.kind == HostKind::Eas;
    let ios = available.contains(&Platform::Ios);
    let android = available.contains(&Platform::Android);
    let title = match available.first() {
        Some(_) if eas && ios && android => format!(
            "{label} starts iOS Simulators and Android emulators in the cloud with Expo Simulators."
        ),
        Some(_) if eas && ios => {
            format!("{label} starts iOS Simulators in the cloud with Expo Simulators.")
        }
        Some(_) if eas => {
            format!("{label} starts Android emulators in the cloud with Expo Simulators.")
        }
        Some(Platform::Ios) => "Xcode and iOS Simulator are available.".to_owned(),
        Some(Platform::Android) => "The Android SDK and Emulator are available.".to_owned(),
        None if eas => "Expo Simulators is unavailable on this host.".to_owned(),
        None => "No simulator or emulator tools are available on this host.".to_owned(),
    };
    let mut details = Vec::new();
    if !eas && ios && android {
        details.push("The Android SDK and Emulator are available too.".to_owned());
    }
    for one in host.platforms.iter().filter(|one| !one.available) {
        let reason = one.reason.clone();
        details.push(reason.unwrap_or_else(|| format!("{} is unavailable.", one.platform.name())));
    }
    let listed = service
        .devices
        .iter()
        .any(|device| device.host == host.id && device.platform == Platform::Android);
    let uncertain = service
        .host_states
        .values()
        .any(|state| incomplete(state).contains(&Platform::Android));
    if !eas && !uncertain && of(Platform::Android).is_none_or(|one| one.available) && !listed {
        details.push(
            "No Android virtual devices found. Create one in Android Studio's Device Manager, then \
             refresh."
                .to_owned(),
        );
    }
    if service.agent_access && !available.is_empty() {
        details.push("Agents can boot a device when they need one.".to_owned());
    }
    Note {
        available: !available.is_empty(),
        title,
        details: details.join(" "),
    }
}

/// The lists of a ready host that may miss devices.
#[must_use]
pub fn incomplete(state: &super::HostState) -> &[Platform] {
    if state.status == Status::Ready {
        &state.incomplete
    } else {
        &[]
    }
}

/// The warning over the list when a ready host had trouble looking for devices.
#[must_use]
pub fn discovery_warning(host: &str, incomplete: &[Platform]) -> String {
    let names: Vec<&str> = incomplete.iter().map(|platform| platform.name()).collect();
    match names.as_slice() {
        [first, second] => format!("{first} and {second} lists on {host} may be incomplete."),
        [one] => format!("{one} list on {host} may be incomplete."),
        _ => format!("Device discovery on {host} reported a warning."),
    }
}

/// The line of one platform in the setup steps: whether it is ready, and the words.
#[must_use]
pub fn platform_status(service: &Service, platform: Platform) -> (bool, String) {
    let listed = service.devices.iter().any(|one| one.platform == platform);
    let uncertain = service
        .host_states
        .values()
        .any(|state| incomplete(state).contains(&Platform::Android));
    if platform == Platform::Android && !listed && uncertain {
        let words =
            "The Android device list may be incomplete. Check the device host and try again.";
        return (false, words.to_owned());
    }
    let availabilities: Vec<_> = (service.hosts.iter())
        .flat_map(|host| {
            let of = host.platforms.iter().filter(|one| one.platform == platform);
            of.map(move |one| (host, one))
        })
        .collect();
    let supporting: Vec<&Host> = (availabilities.iter())
        .filter(|(_, one)| one.available)
        .map(|(host, _)| *host)
        .collect();
    let name = platform.name();
    if supporting.is_empty() {
        let reason = availabilities
            .first()
            .and_then(|(_, one)| one.reason.clone());
        let words = reason.unwrap_or_else(|| format!("{name} support was not detected."));
        return (false, words);
    }
    let ready: Vec<&&Host> = (supporting.iter())
        .filter(|host| {
            let state = service.host_states.get(&host.id);
            state.is_some_and(|state| state.status == Status::Ready)
                || (host.kind == HostKind::Local && service.status == Status::Ready)
        })
        .collect();
    if !ready.is_empty() && !listed {
        let trouble = ready.iter().any(|host| {
            let state = service.host_states.get(&host.id);
            state.is_some_and(|state| state.incomplete.contains(&platform))
        });
        let words = if trouble {
            format!("No {name} devices were listed because device discovery reported a problem.")
        } else if platform == Platform::Ios {
            "Xcode is installed, but no iOS Simulator is available. Install a runtime in Xcode \
             Settings → Components."
                .to_owned()
        } else {
            "The Android SDK is installed, but no Android device was found. Connect a phone with \
             USB debugging on, or create a virtual device in Android Studio → Device Manager."
                .to_owned()
        };
        return (false, words);
    }
    let remote = (supporting.iter().all(|host| host.kind != HostKind::Local))
        .then(|| supporting.first())
        .flatten();
    let words = match (remote, platform) {
        (Some(host), Platform::Ios) if host.kind == HostKind::Eas => format!(
            "{} starts iOS Simulators in the cloud with Expo Simulators.",
            host.label
        ),
        (Some(host), Platform::Android) if host.kind == HostKind::Eas => format!(
            "{} starts Android emulators in the cloud with Expo Simulators.",
            host.label
        ),
        (Some(host), Platform::Ios) => {
            format!("Xcode and iOS Simulator are available on {}.", host.label)
        }
        (Some(host), Platform::Android) => format!(
            "The Android SDK and Emulator are available on {}.",
            host.label
        ),
        (None, Platform::Ios) => "Xcode and iOS Simulator are available.".to_owned(),
        (None, Platform::Android) => "The Android SDK is available.".to_owned(),
    };
    (true, words)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn service(platforms: &serde_json::Value) -> Service {
        Service::read(&json!({
            "hostStatus": "idle", "hostStatuses": {},
            "hosts": [{"id": "local", "label": "This machine", "kind": "local",
                       "platforms": platforms}],
            "devices": [], "sessions": [], "onboardingCompleted": true,
            "agentAccessEnabled": true,
        }))
        .expect("a snapshot")
    }

    #[test]
    fn a_machine_without_tools_says_why() {
        let service = service(&json!([
            {"platform": "ios", "available": false, "reason": "iOS needs a Mac."},
            {"platform": "android", "available": false},
        ]));
        let note = availability(&service, &service.hosts[0]);
        assert!(!note.available);
        assert_eq!(
            note.title,
            "No simulator or emulator tools are available on this host."
        );
        assert_eq!(note.details, "iOS needs a Mac. Android is unavailable.");
        assert_eq!(
            platform_status(&service, Platform::Ios),
            (false, "iOS needs a Mac.".to_owned())
        );
    }

    #[test]
    fn a_machine_with_an_sdk_and_no_device() {
        let service = service(&json!([{"platform": "android", "available": true}]));
        let note = availability(&service, &service.hosts[0]);
        assert_eq!(note.title, "The Android SDK and Emulator are available.");
        assert_eq!(
            note.details,
            "No Android virtual devices found. Create one in Android Studio's Device Manager, then \
             refresh. Agents can boot a device when they need one."
        );
        assert_eq!(
            platform_status(&service, Platform::Android),
            (true, "The Android SDK is available.".to_owned())
        );
    }
}
