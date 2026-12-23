//! A machine with one Android emulator for the server to find: shell scripts as the SDK's
//! programs and as Node, and `devices.py` as the device hub. No device tool is run.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::Home;

/// What the server installs when it does not find it, which a test must not wait for.
const TOOLS: [(&str, &str, &str); 2] = [
    ("expo-device-hub", "HUB_VERSION", "dist/server/cli.mjs"),
    ("agent-device", "AGENT_VERSION", "bin/agent-device.mjs"),
];

pub(crate) fn program(path: &Path, text: &str) {
    std::fs::write(path, text).expect("a script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(path, run).expect("a program");
}

/// What a server of this home needs to find the machine, if it has one. Its `node` is in the
/// home's `bin`, which is on the server's `PATH`.
pub(crate) fn environment(home: &Home) -> Option<(&'static str, PathBuf)> {
    let sdk = home.path().join("devices/sdk");
    sdk.is_dir().then_some(("ANDROID_HOME", sdk))
}

impl Home {
    /// Gives the server a machine with the device hub switched on and set up, and one Android
    /// emulator, `Pixel_9`, which is running.
    #[must_use]
    pub fn devices(self) -> Self {
        let folder = self.path().join("devices");
        let (bin, sdk) = (self.path().join("bin"), folder.join("sdk"));
        for made in [&bin, &sdk.join("platform-tools"), &sdk.join("emulator")] {
            std::fs::create_dir_all(made).expect("a folder");
        }
        std::fs::write(folder.join("video.h264"), include_bytes!("screen.h264")).expect("a video");
        let hub = folder.join("hub.py");
        std::fs::write(&hub, include_str!("devices.py")).expect("the hub");
        // The server runs the hub as `node <cli.mjs> --port <port> …`.
        let node = format!(
            "#!/bin/sh\n\
             if [ \"$1\" = -e ]; then case \"$2\" in *-encoders*) echo ' V....D libx264';; esac; \
             exit 0; fi\n\
             case \"$1\" in *cli.mjs) exec python3 -I -u '{}' \"$3\" '{}';; esac\n\
             exit 1\n",
            hub.display(),
            folder.display()
        );
        program(&bin.join("node"), &node);
        // What is done to the emulator goes into the hub's log, and its appearance is kept.
        let adb = format!(
            "#!/bin/sh\n\
             case \"$*\" in\n\
             devices*) printf 'List of devices attached\\nemulator-5554\\tdevice\\n';;\n\
             *sys.boot_completed*) echo 1;;\n\
             *'uimode night') if [ -f '{night}' ]; then echo 'Night mode: yes'; \
             else echo 'Night mode: no'; fi;;\n\
             *'uimode night yes') echo \"adb $*\" >> '{log}'; : > '{night}';;\n\
             *'uimode night no') echo \"adb $*\" >> '{log}'; rm -f '{night}';;\n\
             *'get system font_scale') echo 1.0;;\n\
             *'dumpsys window') echo '  mCurrentFocus=Window{{1 u0 dev.example.app/.Main}}';;\n\
             esac\n",
            night = folder.join("night").display(),
            log = folder.join("hub.log").display(),
        );
        program(&sdk.join("platform-tools/adb"), &adb);
        program(
            &sdk.join("emulator/emulator"),
            "#!/bin/sh\ncase \"$1\" in -list-avds) echo Pixel_9;; esac\n",
        );
        let source = include_str!("../../../../crates/talia-devices/src/toolchain.rs");
        for (name, constant, entry) in TOOLS {
            let version = source.split_once(&format!("pub const {constant}: &str = \""));
            let version = version.and_then(|(_, rest)| rest.split_once('"'));
            let (version, _) = version.expect("the version the server looks for");
            let install = self.path().join("base/tools").join(name).join(version);
            let entry = install.join("node_modules").join(name).join(entry);
            std::fs::create_dir_all(entry.parent().expect("a folder")).expect("a folder");
            std::fs::write(entry, "").expect("a file");
            std::fs::write(install.join(".install-complete"), version).expect("a file");
        }
        let path = self.path().join("base/userdata/settings.json");
        let settings = std::fs::read_to_string(&path).expect("the settings");
        let mut settings = talia_json::parse(&settings).expect("JSON");
        settings["enableDeviceSupport"] = json!(true);
        settings["deviceOnboardingCompleted"] = json!(true);
        std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
        self
    }

    /// What the emulator's video is from now on: H.264 with access unit delimiters.
    pub fn video(&self, stream: &[u8]) {
        std::fs::write(self.path().join("devices/video.h264"), stream).expect("a video");
    }

    /// What the device hub was asked, one line each: `POST <path>`, `socket <path>`,
    /// `input <message>`, and `adb <arguments>` for what changed the emulator.
    #[must_use]
    pub fn hub_log(&self) -> String {
        let log = self.path().join("devices/hub.log");
        std::fs::read_to_string(log).unwrap_or_default()
    }
}
