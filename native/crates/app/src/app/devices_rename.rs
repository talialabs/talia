//! Renaming a device's tab (`renameDevice`): its menu or a double press writes over the name. The
//! name is the tab's alone; the device keeps its own.

use rune::TextEdit;

use super::Main;
use super::right::Surface;

/// The name of a device's tab while it is being written.
pub struct Renaming {
    pub thread: String,
    /// The surface's id.
    pub surface: String,
    pub text: TextEdit,
}

impl Main {
    /// The device that the tab shows, and its thread.
    fn device_of_tab(&self, tab: &str) -> Option<(String, super::devices::DeviceTab)> {
        let tab = self.tab_pane()?.tabs.iter().find(|one| one.id == tab)?;
        let held = self.held_of(tab)?;
        let Surface::Device(Some(device)) = held.surface else {
            return None;
        };
        Some((held.thread, device))
    }

    /// Writes over the name of a tab that shows a device. False for another tab.
    pub fn rename_device_tab(&mut self, tab: &str) -> bool {
        let Some((thread, device)) = self.device_of_tab(tab) else {
            return false;
        };
        let name = device.name.clone();
        self.devices.renaming = Some(Renaming {
            thread,
            surface: Surface::Device(Some(device)).id(),
            text: TextEdit::new(name),
        });
        true
    }

    /// The name being written, if it is this tab's.
    #[must_use]
    pub fn renaming_device(&self, tab: &str) -> Option<&Renaming> {
        let (thread, device) = self.device_of_tab(tab)?;
        let surface = Surface::Device(Some(device)).id();
        (self.devices.renaming.as_ref())
            .filter(|one| one.thread == thread && one.surface == surface)
    }

    pub fn device_name_text(&mut self) -> Option<&mut TextEdit> {
        self.devices.renaming.as_mut().map(|one| &mut one.text)
    }

    pub fn cancel_device_rename(&mut self) {
        self.devices.renaming = None;
    }

    /// Gives the tab what was written; nothing gives it the device's own name again.
    pub fn commit_device_rename(&mut self) {
        let Some(renaming) = self.devices.renaming.take() else {
            return;
        };
        let surfaces = self.surfaces_of(&renaming.thread);
        let found = surfaces
            .into_iter()
            .find(|one| one.id() == renaming.surface);
        let Some(Surface::Device(Some(mut device))) = found else {
            return;
        };
        let written = renaming.text.text.trim();
        device.name = if written.is_empty() {
            let service = self.devices.service.as_ref();
            let known = service.and_then(|service| service.device(&device.target));
            known.map_or(device.name, |known| known.name.clone())
        } else {
            written.to_owned()
        };
        self.note_surface(&Surface::Device(Some(device)));
    }
}
