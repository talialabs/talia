//! Folding an Android emulator: the hinge is read while its screen is shown, again when the
//! screen's size changes, and the two buttons set it (`DeviceAndroidFoldControls.tsx`).

use serde_json::Value;
use talia_native_client::browser::stream::Seen;
use talia_native_client::client::Action as Ask;
use talia_native_client::devices::duo::{self, Command, Hinge, Pose, Shape};
use talia_native_client::devices::fold::{self, Fold, Posture};
use talia_native_client::devices::{Platform, Target};
use talia_native_client::time::Millis;

use super::Main;
use super::devices_tools::HUB;

/// `createDuoControl`'s patience.
const DUO_PATIENCE: i64 = 5_000;

/// The fold of the device that a pane shows.
#[derive(Debug, Default)]
pub struct Folding {
    target: Option<Target>,
    /// The screen's size the hinge was last read at: folding changes it.
    size: (u32, u32),
    /// The read or the change that is under way.
    follow: Option<u64>,
    pub fold: Option<Fold>,
    /// A posture was asked for and no answer is there: it is not read meanwhile, or the old
    /// one could be shown.
    pub pending: bool,
    pub error: Option<String>,
    /// The iPhone Duo's commands.
    pub duo: duo::Control,
    /// When the command of this number is given up.
    due: Option<(u64, Millis)>,
    /// How the phone was held when it was last at rest, and when a stand was chosen.
    vertical: Option<bool>,
    stand_vertical: bool,
}

/// The Duo's shape and stands as its buttons show them.
#[derive(Clone, Copy, Debug)]
pub struct Duo {
    pub hinge: Hinge,
    pub shape: Shape,
    pub stand: bool,
    pub vertical: bool,
}

impl Main {
    /// Reads the hinge of what has come into view, or of what has changed its size.
    pub(super) fn sync_device_fold(&mut self) {
        let live = self.device.live.as_ref();
        let live = live.filter(|live| live.platform == Platform::Android);
        let wanted = live.and_then(|live| Some((live.target.clone(), live.size?)));
        let folding = &self.device.folding;
        match wanted {
            None => {
                // Without a picture of another device there is nothing to keep it for.
                let gone = live.is_none_or(|live| folding.target.as_ref() != Some(&live.target));
                if gone && folding.target.is_some() {
                    self.stop_device_fold();
                    self.device.folding = Folding::default();
                }
            }
            Some((target, size)) => {
                if folding.target.as_ref() != Some(&target) {
                    self.stop_device_fold();
                    self.device.folding = Folding {
                        target: Some(target),
                        ..Folding::default()
                    };
                } else if folding.size == size || folding.pending {
                    return;
                }
                self.device.folding.size = size;
                self.read_device_fold();
            }
        }
    }

    fn stop_device_fold(&mut self) {
        if let Some(number) = self.device.folding.follow.take() {
            self.act(Ask::Unwatch { number });
        }
    }

    fn read_device_fold(&mut self) {
        let Some(target) = self.device.folding.target.clone() else {
            return;
        };
        self.ask_device_fold(fold::read(&target));
    }

    fn ask_device_fold(&mut self, follow: talia_native_client::devices::hub::Follow) {
        self.stop_device_fold();
        self.devices_tools.follows += 1;
        let number = HUB + self.devices_tools.follows;
        self.device.folding.follow = Some(number);
        self.act(Ask::DeviceHub { number, follow });
    }

    /// Folds or unfolds the shown device.
    pub fn set_device_fold(&mut self, posture: Posture) {
        let folding = &self.device.folding;
        let Some(target) = folding.target.clone().filter(|_| !folding.pending) else {
            return;
        };
        self.device.folding.pending = true;
        self.device.folding.error = None;
        self.ask_device_fold(fold::set(&target, posture));
    }

    /// What the hub said to the pane's read or change. False for what is not its.
    pub(super) fn device_fold_seen(&mut self, number: u64, seen: &Seen) -> bool {
        if self.device.folding.follow != Some(number) {
            return false;
        }
        if let Seen::Said(value) = seen {
            self.device_fold_said(value);
        }
        true
    }

    fn device_fold_said(&mut self, value: &Value) {
        let folding = &mut self.device.folding;
        folding.follow = None;
        let changed = std::mem::take(&mut folding.pending);
        let failed = value["error"].as_str().map(str::to_owned);
        let failed = failed.or_else(|| {
            let read = Fold::read(value);
            folding.fold = read.or(folding.fold);
            read.is_none()
                .then(|| "Unexpected Android fold response.".to_owned())
        });
        if changed {
            folding.error = failed;
            // What was asked may have been done although no answer came: look.
            if folding.error.is_some() {
                self.read_device_fold();
            }
        }
    }

    /// Nothing for a screen with no hinge.
    #[must_use]
    pub fn device_duo(&self) -> Option<Duo> {
        let screen = self.device.live.as_ref()?.screen?;
        let hinge = screen.hinge?;
        let now = duo::state(hinge, screen.orientation);
        let kept = self.device.folding.vertical.unwrap_or(now.vertical);
        let settled = if now.settled { now.vertical } else { kept };
        let stood = self.device.folding.stand_vertical;
        Some(Duo {
            hinge,
            shape: now.shape,
            stand: now.stand,
            vertical: if now.stand { stood } else { settled },
        })
    }

    pub(super) fn device_duo_screen(&mut self) {
        let screen = self.device.live.as_ref().and_then(|live| live.screen);
        if let Some(screen) = screen
            && let Some(hinge) = screen.hinge
        {
            let now = duo::state(hinge, screen.orientation);
            if now.settled {
                self.device.folding.vertical = Some(now.vertical);
            }
        }
        self.device.folding.duo.screen_came();
        self.send_duo();
    }

    pub(super) fn device_duo_answer(&mut self, reply: &Value) {
        self.device.folding.duo.answered(reply);
        self.send_duo();
    }

    /// Folds to so many degrees; a phone on a stand is first held as it stood.
    pub fn set_duo_angle(&mut self, degrees: u16) {
        let Some(duo) = self.device_duo() else {
            return;
        };
        if duo.stand {
            let to = duo::hold(duo.vertical, duo.hinge);
            self.ask_duo(Command::Orientation(to));
        }
        self.ask_duo(Command::Angle(degrees));
    }

    /// Stands it as a laptop or a tent.
    pub fn set_duo_stand(&mut self, pose: Pose) {
        let Some(duo) = self.device_duo() else {
            return;
        };
        if !duo.stand {
            self.device.folding.stand_vertical = duo.vertical;
        }
        self.ask_duo(Command::Pose(pose));
    }

    fn ask_duo(&mut self, command: Command) {
        self.device.folding.duo.ask(command);
        self.send_duo();
    }

    fn send_duo(&mut self) {
        let connected = self.device.live.as_ref().is_some_and(|live| live.input);
        let number = self.devices_tools.follows + 1;
        let Some(message) = self.device.folding.duo.send(number) else {
            return;
        };
        self.devices_tools.follows = number;
        if connected {
            self.send_device([message]);
        } else {
            self.device.folding.duo.failed("Device is disconnected.");
        }
    }

    /// Gives up a command that was not answered in time. Returns when to look again.
    pub(crate) fn duo_tick(&mut self, now: Millis) -> Option<Millis> {
        let folding = &mut self.device.folding;
        let number = folding.duo.number();
        if folding.due.map(|due| due.0) != number {
            folding.due = number.map(|number| (number, now + DUO_PATIENCE));
        }
        let (_, due) = folding.due?;
        if now < due {
            return Some(due);
        }
        folding.due = None;
        folding
            .duo
            .failed("Device control timed out. Its position is unknown.");
        None
    }
}
