//! What the program may ask for: surfaces, shared memory, windows with menus, a pointer, a
//! keyboard and a clipboard. That is what GTK needs.
//!
//! What is dragged stays within its window ([`crate::drag`]), and the cursor's picture is not used.

use std::fs::File;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use wayland_protocols::xdg::shell::server::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};
use wayland_server::backend::{ClientId, ObjectId};
use wayland_server::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
    wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_region, wl_seat, wl_shm, wl_shm_pool,
    wl_subcompositor, wl_subsurface, wl_surface, wl_touch,
};
use wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};

use crate::drag::Has;
use crate::pixels::Part;
use crate::seat::give;
use crate::state::{Buffer, Pool, Role, State};

pub(crate) fn offer(handle: &DisplayHandle) {
    handle.create_global::<State, wl_compositor::WlCompositor, ()>(4, ());
    handle.create_global::<State, wl_subcompositor::WlSubcompositor, ()>(1, ());
    handle.create_global::<State, wl_shm::WlShm, ()>(1, ());
    handle.create_global::<State, wl_output::WlOutput, ()>(2, ());
    handle.create_global::<State, wl_seat::WlSeat, ()>(5, ());
    handle.create_global::<State, wl_data_device_manager::WlDataDeviceManager, ()>(3, ());
    handle.create_global::<State, xdg_wm_base::XdgWmBase, ()>(2, ());
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a request comes to: the state, the object, the request, its data and new objects.
macro_rules! answers {
    ($of:ty, $data:ty, |$state:pat_param, $on:pat_param, $request:pat_param, $with:pat_param, $init:pat_param| $does:block) => {
        answers!($of, $data, |$state, $on, $request, $with, $init| $does, |_, _, _| {});
    };
    ($of:ty, $data:ty, |$state:pat_param, $on:pat_param, $request:pat_param, $with:pat_param, $init:pat_param| $does:block, |$left:pat_param, $gone:pat_param, $had:pat_param| $ends:block) => {
        impl Dispatch<$of, $data> for State {
            fn request(
                $state: &mut Self,
                _: &Client,
                $on: &$of,
                $request: <$of as Resource>::Request,
                $with: &$data,
                _: &DisplayHandle,
                $init: &mut DataInit<'_, Self>,
            ) $does

            fn destroyed($left: &mut Self, _: ClientId, $gone: &$of, $had: &$data) $ends
        }
    };
}

/// What a program gets that binds a global.
macro_rules! binds {
    ($of:ty, |$state:pat_param, $new:ident| $does:block) => {
        impl GlobalDispatch<$of, ()> for State {
            fn bind(
                $state: &mut Self,
                _: &DisplayHandle,
                _: &Client,
                $new: New<$of>,
                (): &(),
                init: &mut DataInit<'_, Self>,
            ) {
                let $new = init.init($new, ());
                $does
            }
        }
    };
}

// Surfaces.

binds!(wl_compositor::WlCompositor, |_, _new| {});
answers!(
    wl_compositor::WlCompositor,
    (),
    |state, _, request, (), init| {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                let surface = init.init(id, ());
                state.add(surface);
            }
            wl_compositor::Request::CreateRegion { id } => {
                init.init(id, ());
            }
            _ => {}
        }
    }
);
answers!(wl_region::WlRegion, (), |_, _, _, (), _| {});
answers!(wl_callback::WlCallback, (), |_, _, _, (), _| {});
answers!(
    wl_surface::WlSurface,
    (),
    |state, surface, request, (), init| {
        match request {
            wl_surface::Request::Frame { callback } => {
                let callback = init.init(callback, ());
                state.call_back(callback);
            }
            said => state.say(surface, said),
        }
    },
    |state, surface, ()| {
        state.remove(&surface.id());
    }
);

binds!(wl_subcompositor::WlSubcompositor, |_, _new| {});
answers!(
    wl_subcompositor::WlSubcompositor,
    (),
    |state, _, request, (), init| {
        if let wl_subcompositor::Request::GetSubsurface {
            id,
            surface,
            parent,
        } = request
        {
            let of = surface.id();
            init.init(id, of.clone());
            let parent = parent.id();
            state.take_role(&of, Role::Part { parent, at: [0, 0] });
        }
    }
);
answers!(
    wl_subsurface::WlSubsurface,
    ObjectId,
    |state, _, request, surface, _| {
        if let wl_subsurface::Request::SetPosition { x, y } = request {
            state.put_part(surface, [x, y]);
        }
    },
    |state, _, surface| {
        state.unroll(surface);
    }
);

// Shared memory.

binds!(wl_shm::WlShm, |_, shm| {
    shm.format(wl_shm::Format::Argb8888);
    shm.format(wl_shm::Format::Xrgb8888);
});
answers!(wl_shm::WlShm, (), |state, _, request, (), init| {
    if let wl_shm::Request::CreatePool { id, fd, size } = request {
        let pool = Pool {
            file: state.shows.then(|| File::from(fd)),
            size: Mutex::new(size),
        };
        init.init(id, Arc::new(pool));
    }
});
answers!(
    wl_shm_pool::WlShmPool,
    Arc<Pool>,
    |_, on, request, pool, init| {
        match request {
            wl_shm_pool::Request::CreateBuffer {
                id,
                offset,
                width,
                height,
                stride,
                format,
            } => {
                let buffer = Buffer {
                    pool: Arc::clone(pool),
                    offset,
                    width,
                    height,
                    stride,
                    format: match format {
                        WEnum::Value(format) => format,
                        // Is refused as every other that was not offered.
                        WEnum::Unknown(_) => wl_shm::Format::C8,
                    },
                };
                let is_sound = buffer.is_sound();
                init.init(id, buffer);
                if !is_sound {
                    on.post_error(wl_shm::Error::InvalidStride, "no such picture in the pool");
                }
            }
            wl_shm_pool::Request::Resize { size } => {
                let mut now = lock(&pool.size);
                *now = size.max(*now);
            }
            _ => {}
        }
    }
);
answers!(wl_buffer::WlBuffer, Buffer, |_, _, _, _, _| {});

// The screen.

binds!(wl_output::WlOutput, |state, output| {
    output.geometry(
        0,
        0,
        0,
        0,
        wl_output::Subpixel::Unknown,
        "talia".to_owned(),
        "app".to_owned(),
        wl_output::Transform::Normal,
    );
    state.describe(&output, true);
    state.outputs.push(output);
});
answers!(
    wl_output::WlOutput,
    (),
    |_, _, _, (), _| {},
    |state, output, ()| {
        state.outputs.retain(|one| one != output);
    }
);

// Windows and menus.

/// Where a menu is to be.
#[derive(Clone, Copy, Debug, Default)]
struct Wanted {
    size: [i32; 2],
    /// What it hangs on, in its parent's window.
    anchor: Part,
    /// Which edge of that, and to which side it goes from there: -1, 0 or 1 across and down.
    edge: [i32; 2],
    way: [i32; 2],
    offset: [i32; 2],
    /// Whether it may go to the other side for want of room, across and down.
    turns: [bool; 2],
}

impl Wanted {
    /// Its place along one side, when it hangs on `edge` and goes `way`.
    fn along(&self, side: usize, edge: i32, way: i32, offset: i32) -> i32 {
        let part = |of: i32, half: i32| of / 2 * (half + 1) + of % 2 * i32::from(half == 1);
        let from = self.anchor[side].saturating_add(part(self.anchor[side + 2], edge));
        from.saturating_sub(part(self.size[side], -way))
            .saturating_add(offset)
    }

    /// Its place in the parent's window, which stands at `parent` in a window of `room`. It is
    /// turned over and moved so that it is seen.
    fn place(&self, parent: [i32; 2], room: [i32; 2]) -> [i32; 2] {
        [0, 1].map(|side| {
            let last = room[side].saturating_sub(self.size[side]);
            let fits = |at: i32| (0..=last).contains(&at.saturating_add(parent[side]));
            let (edge, way, offset) = (self.edge[side], self.way[side], self.offset[side]);
            let mut at = self.along(side, edge, way, offset);
            if !fits(at) && self.turns[side] {
                let turned = self.along(side, -edge, -way, -offset);
                if fits(turned) {
                    at = turned;
                }
            }
            at.saturating_add(parent[side]).min(last).max(0) - parent[side]
        })
    }
}

/// The number of an edge or a corner as a way across and one down. Both kinds are numbered alike.
fn sides(number: u32) -> [i32; 2] {
    match number {
        1 => [0, -1],
        2 => [0, 1],
        3 => [-1, 0],
        4 => [1, 0],
        5 => [-1, -1],
        6 => [-1, 1],
        7 => [1, -1],
        8 => [1, 1],
        _ => [0, 0],
    }
}

binds!(xdg_wm_base::XdgWmBase, |_, _new| {});
answers!(xdg_wm_base::XdgWmBase, (), |_, _, request, (), init| {
    match request {
        xdg_wm_base::Request::CreatePositioner { id } => {
            init.init(id, Mutex::new(Wanted::default()));
        }
        xdg_wm_base::Request::GetXdgSurface { id, surface } => {
            init.init(id, surface.id());
        }
        _ => {}
    }
});
answers!(
    xdg_positioner::XdgPositioner,
    Mutex<Wanted>,
    |_, _, request, wanted, _| {
        use xdg_positioner::Request;
        let mut wanted = lock(wanted);
        match request {
            Request::SetSize { width, height } => wanted.size = [width.max(1), height.max(1)],
            Request::SetAnchorRect {
                x,
                y,
                width,
                height,
            } => wanted.anchor = [x, y, width.max(0), height.max(0)],
            Request::SetAnchor { anchor } => wanted.edge = sides(anchor.into()),
            Request::SetGravity { gravity } => wanted.way = sides(gravity.into()),
            Request::SetOffset { x, y } => wanted.offset = [x, y],
            Request::SetConstraintAdjustment {
                constraint_adjustment,
            } => {
                let may: u32 = constraint_adjustment.into();
                wanted.turns = [may & 4 != 0, may & 8 != 0];
            }
            _ => {}
        }
    }
);
answers!(
    xdg_surface::XdgSurface,
    ObjectId,
    |state, on, request, surface, init| {
        match request {
            xdg_surface::Request::GetToplevel { id } => {
                let window = init.init(id, surface.clone());
                state.take_role(surface, Role::Window(on.clone(), window));
            }
            xdg_surface::Request::GetPopup {
                id,
                parent,
                positioner,
            } => {
                let popup = init.init(id, surface.clone());
                let parent = parent.and_then(|parent| parent.data::<ObjectId>().cloned());
                let wanted = positioner
                    .data::<Mutex<Wanted>>()
                    .map(|wanted| *lock(wanted));
                let (Some(parent), Some(wanted)) = (parent, wanted) else {
                    popup.popup_done();
                    return;
                };
                let corner = state.window_corner(&parent);
                let Some(room) = state.room(&parent) else {
                    popup.popup_done();
                    return;
                };
                let at = wanted.place(corner, room);
                state.take_role(
                    surface,
                    Role::Menu {
                        surface: on.clone(),
                        popup,
                        parent,
                        at,
                        size: wanted.size,
                        grabs: false,
                    },
                );
            }
            xdg_surface::Request::SetWindowGeometry {
                x,
                y,
                width,
                height,
            } => state.set_geometry(surface, [x, y, width, height]),
            _ => {}
        }
    }
);
answers!(
    xdg_toplevel::XdgToplevel,
    ObjectId,
    |state, _, request, surface, _| {
        if let xdg_toplevel::Request::SetTitle { title } = request {
            state.entitle(surface, &title);
        }
    },
    |state, _, surface| {
        state.unroll(surface);
    }
);
answers!(
    xdg_popup::XdgPopup,
    ObjectId,
    |state, _, request, surface, _| {
        if let xdg_popup::Request::Grab { .. } = request {
            state.grab(surface);
        }
    },
    |state, _, surface| {
        state.unroll(surface);
    }
);

// The pointer and the keys.

binds!(wl_seat::WlSeat, |_, seat| {
    seat.capabilities(wl_seat::Capability::Pointer | wl_seat::Capability::Keyboard);
    if seat.version() >= 2 {
        seat.name("app".to_owned());
    }
});
answers!(wl_seat::WlSeat, (), |state, _, request, (), init| {
    match request {
        wl_seat::Request::GetPointer { id } => {
            let pointer = init.init(id, ());
            state.seat.pointers.push(pointer);
        }
        wl_seat::Request::GetKeyboard { id } => {
            let keyboard = init.init(id, ());
            state.give_map(&keyboard);
            if keyboard.version() >= 4 {
                keyboard.repeat_info(0, 0);
            }
            state.seat.keyboards.push(keyboard);
        }
        wl_seat::Request::GetTouch { id } => {
            init.init(id, ());
        }
        _ => {}
    }
});
answers!(wl_touch::WlTouch, (), |_, _, _, (), _| {});
answers!(
    wl_pointer::WlPointer,
    (),
    |_, _, _, (), _| {},
    |state, pointer, ()| {
        state.seat.pointers.retain(|one| one != pointer);
    }
);
answers!(
    wl_keyboard::WlKeyboard,
    (),
    |_, _, _, (), _| {},
    |state, keyboard, ()| {
        state.seat.keyboards.retain(|one| one != keyboard);
    }
);

// The clipboard.

type Names = Mutex<Has>;

binds!(wl_data_device_manager::WlDataDeviceManager, |_, _new| {});
answers!(
    wl_data_device_manager::WlDataDeviceManager,
    (),
    |state, _, request, (), init| {
        match request {
            wl_data_device_manager::Request::CreateDataSource { id } => {
                init.init(id, Names::default());
            }
            wl_data_device_manager::Request::GetDataDevice { id, .. } => {
                let device = init.init(id, ());
                state.seat.devices.push(device);
            }
            _ => {}
        }
    }
);
answers!(
    wl_data_source::WlDataSource,
    Names,
    |state, _, request, names, _| {
        match request {
            wl_data_source::Request::Offer { mime_type } if state.shows => {
                lock(names).names.push(mime_type);
            }
            wl_data_source::Request::SetActions {
                dnd_actions: WEnum::Value(actions),
            } => lock(names).actions = actions,
            _ => {}
        }
    },
    |state, source, _| {
        state.source_gone(source);
    }
);
answers!(
    wl_data_device::WlDataDevice,
    (),
    |state, _, request, (), _| {
        match request {
            wl_data_device::Request::StartDrag {
                source: Some(source),
                icon,
                ..
            } => state.drag(source, icon.as_ref()),
            wl_data_device::Request::SetSelection {
                source: Some(source),
                ..
            } => state.copied(&source),
            _ => {}
        }
    },
    |state, device, ()| {
        state.seat.devices.retain(|one| one != device);
    }
);
answers!(
    wl_data_offer::WlDataOffer,
    Arc<str>,
    |_, _, request, text, _| {
        if let wl_data_offer::Request::Receive { fd, .. } = request {
            give(Arc::clone(text), fd);
        }
    }
);
answers!(
    wl_data_offer::WlDataOffer,
    wl_data_source::WlDataSource,
    |state, offer, request, source, _| {
        state.offered(offer, source, request);
    },
    |state, offer, source| {
        state.offer_gone(offer, source);
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    /// A list of 100 by 60 under a field of 80 by 20.
    fn list(x: i32, y: i32) -> Wanted {
        Wanted {
            size: [100, 60],
            anchor: [x, y, 80, 20],
            edge: sides(6),
            way: sides(8),
            offset: [0, 0],
            turns: [false, true],
        }
    }

    #[test]
    fn a_menu_is_put_where_it_is_seen() {
        let room = [300, 200];
        assert_eq!(list(10, 10).place([0, 0], room), [10, 30]);
        // Over the field where there is no room under it, and moved in from the right.
        assert_eq!(list(250, 170).place([0, 0], room), [200, 110]);
        // The parent stands somewhere itself: the place is still from there.
        assert_eq!(list(10, 10).place([50, 120], room), [10, -50]);
        // Larger than the window: its beginning is seen.
        assert_eq!(list(10, 10).place([0, 0], [50, 40]), [0, 0]);
        let middle = Wanted {
            edge: sides(0),
            way: sides(0),
            ..list(100, 100)
        };
        assert_eq!(middle.place([0, 0], room), [90, 80]);
    }
}
