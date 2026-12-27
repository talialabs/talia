//! What a person drags within a window of the program: a thing of a page to another place in it.
//! Nothing comes into it from outside and nothing goes out, nor into another window: that is
//! another tab, with another page.

use std::sync::{Mutex, PoisonError};

use wayland_server::Resource as _;
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_data_device_manager::DndAction;
use wayland_server::protocol::{wl_data_device, wl_data_offer, wl_data_source, wl_surface};

use crate::state::{Role, State};

/// What may be told of a thing that is dragged. A page chooses what stands behind each name, and WebKitGTK before
/// 2.50.3 gives a page the file itself that a list of links names. So nothing goes along that can name a file: no
/// list of links, no link of Netscape's, no files of a file manager or a portal.
const CARRIED: [&str; 9] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
    "COMPOUND_TEXT",
    "text/html",
    "application/vnd.webkitgtk.smartpaste",
    // What a page set itself, which the engine gives back as words only.
    "org.webkitgtk.WebKit.custom-pasteboard-data",
];

/// What a source of the program says that it has.
#[derive(Debug)]
pub(crate) struct Has {
    pub(crate) names: Vec<String>,
    pub(crate) actions: DndAction,
}

impl Has {
    /// Those of its names that its place hears of.
    fn carried(&self) -> impl Iterator<Item = &String> {
        { self.names.iter() }.filter(|name| CARRIED.contains(&name.as_str()))
    }
}

impl Default for Has {
    fn default() -> Self {
        Self {
            names: Vec::new(),
            actions: DndAction::empty(),
        }
    }
}

/// The surface that the pointer brought it over, and what that was told.
#[derive(Debug)]
struct Over {
    surface: ObjectId,
    device: wl_data_device::WlDataDevice,
    offer: wl_data_offer::WlDataOffer,
    /// It takes one of the names.
    takes: bool,
    action: DndAction,
}

#[derive(Debug)]
pub(crate) struct Drag {
    source: wl_data_source::WlDataSource,
    window: u32,
    over: Option<Over>,
    /// Its picture, and where that is from the pointer.
    icon: Option<(ObjectId, [i32; 2])>,
}

/// Its page is not to think that the place took it: one that hears of a move takes the thing away.
fn leaves(over: &Over, source: &wl_data_source::WlDataSource) {
    over.device.leave();
    source.target(None);
    if source.version() >= 3 && !over.action.is_empty() {
        source.action(DndAction::empty());
    }
}

impl State {
    /// Begins with a press that is held; else it is called off. The request names no window but the pointer's, so
    /// `tabs.c` calls off that of another tab, and nothing is told of it until the pointer goes on.
    pub(crate) fn drag(
        &mut self,
        source: wl_data_source::WlDataSource,
        icon: Option<&wl_surface::WlSurface>,
    ) {
        // GTK takes the first thing that the page allows for done until it hears otherwise.
        if source.version() >= 3 {
            source.action(DndAction::empty());
        }
        let place = self.seat.pointer;
        let (Some((window, ..)), true) = (place, self.shows && self.seat.holds_first()) else {
            return source.cancelled();
        };
        if self.seat.drag.is_some() {
            return source.cancelled();
        }
        self.leave_surface();
        // What is a window or a menu stays one.
        let icon = icon.filter(|icon| {
            let surface = self.surfaces.get(&icon.id());
            surface.is_some_and(|surface| matches!(surface.role, Role::None))
        });
        if let (Some(icon), Some(parent)) = (icon, self.window(window).cloned()) {
            let at = [0, 0];
            self.take_role(&icon.id(), Role::Part { parent, at });
        }
        self.seat.drag = Some(Drag {
            source,
            window,
            over: None,
            icon: icon.map(|icon| (icon.id(), [0, 0])),
        });
        self.put_icon();
    }

    /// Whether this is only the picture of what is dragged.
    pub(crate) fn is_dragged(&self, id: &ObjectId) -> bool {
        let icon = self.seat.drag.as_ref().and_then(|drag| drag.icon.as_ref());
        icon.is_some_and(|(icon, _)| icon == id)
    }

    /// The program moves the picture so that the pointer holds it where it was pressed.
    pub(crate) fn offset(&mut self, id: &ObjectId, by: [i32; 2]) {
        let icon = self.seat.drag.as_mut().and_then(|drag| drag.icon.as_mut());
        if let Some((_, from)) = icon.filter(|(icon, _)| icon == id) {
            *from = [from[0].saturating_add(by[0]), from[1].saturating_add(by[1])];
            self.put_icon();
        }
    }

    /// The picture goes with the pointer.
    fn put_icon(&mut self) {
        let Some(drag) = &self.seat.drag else {
            return;
        };
        let place = { self.seat.pointer }.filter(|(window, ..)| *window == drag.window);
        if let (Some((icon, from)), Some((_, x, y))) = (drag.icon.clone(), place) {
            #[expect(clippy::cast_possible_truncation, reason = "points of a window")]
            let at = [
                (x.round() as i32).saturating_add(from[0]),
                (y.round() as i32).saturating_add(from[1]),
            ];
            self.put_part(&icon, at);
        }
    }

    /// The pointer went on with it.
    pub(crate) fn drags(&mut self) {
        self.put_icon();
        let Some(drag) = &self.seat.drag else {
            return;
        };
        let place = { self.seat.pointer }.filter(|(window, ..)| *window == drag.window);
        let now = place.and_then(|(window, x, y)| self.at(window, x, y));
        let (serial, time) = (self.serial(), self.time());
        let Some(drag) = &mut self.seat.drag else {
            return;
        };
        let is_same = match (&now, &drag.over) {
            (Some((id, ..)), Some(over)) => *id == over.surface,
            (None, None) => return,
            _ => false,
        };
        if is_same {
            if let (Some((_, x, y)), Some(over)) = (now, &drag.over) {
                over.device.motion(time, x, y);
            }
            return;
        }
        if let Some(over) = drag.over.take() {
            leaves(&over, &drag.source);
        }
        let Some((id, x, y)) = now else {
            return;
        };
        let (Some(client), Some(surface)) = (drag.source.client(), self.surfaces.get(&id)) else {
            return;
        };
        // Another program's surface hears nothing of it.
        let of_client =
            |of: Option<wayland_server::Client>| of.is_some_and(|of| of.id() == client.id());
        let mut devices = self.seat.devices.iter();
        let device = devices.find(|device| of_client(device.client()));
        let Some(device) = device.filter(|_| of_client(surface.resource.client())) else {
            return;
        };
        let offer = client.create_resource::<wl_data_offer::WlDataOffer, _, Self>(
            &self.handle,
            device.version(),
            drag.source.clone(),
        );
        let Ok(offer) = offer else {
            return;
        };
        device.data_offer(&offer);
        if let Some(has) = drag.source.data::<Mutex<Has>>() {
            let has = has.lock().unwrap_or_else(PoisonError::into_inner);
            for name in has.carried() {
                offer.offer(name.clone());
            }
            if offer.version() >= 3 {
                offer.source_actions(has.actions);
            }
        }
        device.enter(serial, &surface.resource, x, y, Some(&offer));
        // At once: after a drop the engine takes the next for the last one when it hears of that
        // place alone, and asks the page nothing until it leaves.
        device.motion(time, x, y);
        drag.over = Some(Over {
            surface: id,
            device: device.clone(),
            offer,
            takes: false,
            action: DndAction::empty(),
        });
    }

    /// What the place under the pointer makes of it.
    pub(crate) fn offered(
        &mut self,
        offer: &wl_data_offer::WlDataOffer,
        source: &wl_data_source::WlDataSource,
        request: wl_data_offer::Request,
    ) {
        use wl_data_offer::Request;
        let drag = self.seat.drag.as_mut();
        let over = { drag.and_then(|drag| drag.over.as_mut()) }.filter(|over| over.offer == *offer);
        let is_carried = |name: &String| {
            source.data::<Mutex<Has>>().is_some_and(|has| {
                let has = has.lock().unwrap_or_else(PoisonError::into_inner);
                has.carried().any(|one| one == name)
            })
        };
        match request {
            Request::Accept { mime_type, .. } => {
                if let Some(over) = over {
                    let mime_type = mime_type.filter(is_carried);
                    over.takes = mime_type.is_some();
                    source.target(mime_type);
                }
            }
            Request::Receive { mime_type, fd } if is_carried(&mime_type) => {
                use std::os::fd::AsFd as _;
                source.send(mime_type, fd.as_fd());
            }
            Request::SetActions {
                dnd_actions,
                preferred_action,
            } => {
                let Some(over) = over else {
                    return;
                };
                let known = |of: wayland_server::WEnum<DndAction>| of.into_result().ok();
                let has = source.data::<Mutex<Has>>().map(|has| {
                    let has = has.lock().unwrap_or_else(PoisonError::into_inner);
                    has.actions
                });
                let both = known(dnd_actions).unwrap_or(DndAction::empty())
                    & has.unwrap_or(DndAction::empty());
                let first = [
                    known(preferred_action).unwrap_or(DndAction::empty()),
                    DndAction::Copy,
                    DndAction::Move,
                    DndAction::Ask,
                ];
                let mut first = first.into_iter();
                let action = first.find(|one| !one.is_empty() && both.contains(*one));
                let action = action.unwrap_or(DndAction::empty());
                if std::mem::replace(&mut over.action, action) != action {
                    if offer.version() >= 3 {
                        offer.action(action);
                    }
                    if source.version() >= 3 {
                        source.action(action);
                    }
                }
            }
            Request::Finish => {
                let dropped = self.seat.dropped.take_if(|(one, _)| one == offer);
                if dropped.is_some() && source.version() >= 3 {
                    source.dnd_finished();
                }
            }
            _ => {}
        }
    }

    /// The place is done with what was dropped there. One that did not say so did not take it.
    pub(crate) fn offer_gone(
        &mut self,
        offer: &wl_data_offer::WlDataOffer,
        source: &wl_data_source::WlDataSource,
    ) {
        if { self.seat.dropped.take_if(|(one, _)| one == offer) }.is_some() {
            source.cancelled();
        }
        if let Some(drag) = &mut self.seat.drag {
            drag.over.take_if(|over| over.offer == *offer);
        }
    }

    /// The button is let go, or, where it is no drop, what is dragged goes back.
    pub(crate) fn end_drag(&mut self, is_drop: bool) {
        let Some(drag) = self.seat.drag.take() else {
            return;
        };
        let takes = |over: &Over| {
            is_drop && over.takes && (over.offer.version() < 3 || !over.action.is_empty())
        };
        match drag.over {
            Some(over) if takes(&over) => {
                over.device.drop();
                if drag.source.version() >= 3 {
                    drag.source.dnd_drop_performed();
                }
                // A place that never said what became of the last one did not take it.
                if let Some((_, last)) = self.seat.dropped.replace((over.offer, drag.source)) {
                    last.cancelled();
                }
            }
            over => {
                if let Some(over) = over {
                    leaves(&over, &drag.source);
                }
                drag.source.cancelled();
            }
        }
        if let Some((icon, _)) = drag.icon {
            self.unroll(&icon);
        }
        self.surface_changed();
    }

    /// The program ended what it had to give.
    pub(crate) fn source_gone(&mut self, source: &wl_data_source::WlDataSource) {
        if self
            .seat
            .drag
            .as_ref()
            .is_some_and(|drag| drag.source == *source)
        {
            self.end_drag(false);
        }
    }

    /// The window is closed, or what the pointer was over.
    pub(crate) fn dragged_over_gone(&mut self, id: &ObjectId) {
        if let Some(drag) = &mut self.seat.drag
            && let Some(over) = drag.over.take_if(|over| over.surface == *id)
        {
            leaves(&over, &drag.source);
        }
    }

    pub(crate) fn dragged_in(&self) -> Option<u32> {
        self.seat.drag.as_ref().map(|drag| drag.window)
    }
}
