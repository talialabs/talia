//! The surfaces of the program: what each shows, where it stands, and the picture they make
//! together.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use wayland_protocols::xdg::shell::server::{xdg_popup, xdg_surface, xdg_toplevel};
use wayland_server::backend::ObjectId;
use wayland_server::protocol::{wl_buffer, wl_callback, wl_output, wl_shm, wl_surface};
use wayland_server::{DisplayHandle, Resource as _};

use crate::pixels::{Part, Picture, within};
use crate::seat::Seat;
use crate::{Heard, Size, TITLE, Tell};

/// No side of a picture is longer.
const LONGEST: i32 = 16_384;

/// Memory of the program's that pictures lie in.
#[derive(Debug)]
pub(crate) struct Pool {
    /// None where nothing is shown.
    pub(crate) file: Option<File>,
    pub(crate) size: Mutex<i32>,
}

/// One picture in it.
#[derive(Debug)]
pub(crate) struct Buffer {
    pub(crate) pool: Arc<Pool>,
    pub(crate) offset: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) stride: i32,
    pub(crate) format: wl_shm::Format,
}

impl Buffer {
    /// Whether it lies in its pool, and has pixels that are read here.
    pub(crate) fn is_sound(&self) -> bool {
        let formats = [wl_shm::Format::Argb8888, wl_shm::Format::Xrgb8888];
        let end = i64::from(self.offset) + i64::from(self.stride) * i64::from(self.height);
        let size = *self
            .pool
            .size
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.width > 0
            && self.height > 0
            && self.offset >= 0
            && i64::from(self.stride) >= i64::from(self.width) * 4
            && end <= i64::from(size)
            && formats.contains(&self.format)
    }

    /// Copies a part of it over the same one of `to`, which is as large. It is read, not mapped:
    /// a program that makes its memory shorter cannot end this one.
    fn read(&self, to: &mut Picture, part: Part) -> io::Result<()> {
        let Some(part) = within(part, self.width, self.height) else {
            return Ok(());
        };
        let Some(file) = &self.pool.file else {
            return Ok(());
        };
        let [x, y, width, height] = part.map(|side| usize::try_from(side).unwrap_or(0));
        let place = |side: i32| usize::try_from(side).unwrap_or(0);
        let (stride, across) = (place(self.stride), place(self.width) * 4);
        for row in y..y + height {
            let from = place(self.offset) + row * stride + x * 4;
            let at = row * across + x * 4;
            let into = &mut to.bgra[at..at + width * 4];
            file.read_exact_at(into, u64::try_from(from).unwrap_or(0))?;
            if self.format == wl_shm::Format::Xrgb8888 {
                for pixel in into.as_chunks_mut::<4>().0 {
                    pixel[3] = u8::MAX;
                }
            }
        }
        Ok(())
    }
}

/// What a surface is.
#[derive(Clone, Debug, Default)]
pub(crate) enum Role {
    #[default]
    None,
    Window(xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel),
    Menu {
        surface: xdg_surface::XdgSurface,
        popup: xdg_popup::XdgPopup,
        parent: ObjectId,
        /// From the parent's own corner.
        at: [i32; 2],
        size: [i32; 2],
        grabs: bool,
    },
    Part {
        parent: ObjectId,
        at: [i32; 2],
    },
}

/// What is said of a surface until it commits.
#[derive(Debug, Default)]
struct Pending {
    buffer: Option<Option<wl_buffer::WlBuffer>>,
    /// In the units of the surface, and in pixels.
    damage: Vec<Part>,
    damaged_pixels: Vec<Part>,
    scale: Option<i32>,
    geometry: Option<Part>,
}

#[derive(Debug)]
pub(crate) struct Surface {
    pub(crate) resource: wl_surface::WlSurface,
    pub(crate) role: Role,
    pending: Pending,
    picture: Option<Picture>,
    scale: i32,
    /// The part that counts as the window: without its shadow.
    pub(crate) geometry: Option<Part>,
    was_configured: bool,
    /// Of a window: the one its title says.
    number: u32,
    /// A window that is open, and whose size the app has not said yet.
    waits: bool,
}

/// What the app says about the window of a number.
#[derive(Debug)]
struct Window {
    size: Size,
    /// None until the program opens it.
    surface: Option<ObjectId>,
    /// Something of it is to be seen anew.
    is_stale: bool,
}

impl Surface {
    /// In its own units.
    fn size(&self) -> [i32; 2] {
        let side = |pixels: u32| i32::try_from(pixels).unwrap_or(0) / self.scale;
        { self.picture.as_ref() }.map_or([0, 0], |picture| {
            [side(picture.width), side(picture.height)]
        })
    }

    fn corner(&self) -> [i32; 2] {
        self.geometry.map_or([0, 0], |[x, y, ..]| [x, y])
    }
}

pub(crate) struct State {
    /// Not on the display of the helpers. There nothing is kept that a program sends without end:
    /// pictures, files and what is copied.
    pub(crate) shows: bool,
    pub(crate) handle: DisplayHandle,
    pub(crate) heard: Arc<dyn Fn(Heard) + Send + Sync>,
    pub(crate) started: Instant,
    pub(crate) surfaces: HashMap<ObjectId, Surface>,
    /// Those that are parts of another or menus, in the order they came.
    pub(crate) over: Vec<ObjectId>,
    windows: BTreeMap<u32, Window>,
    pub(crate) outputs: Vec<wl_output::WlOutput>,
    pub(crate) seat: Seat,
    callbacks: Vec<wl_callback::WlCallback>,
    serial: u32,
}

impl State {
    pub(crate) fn new(handle: DisplayHandle, heard: Arc<dyn Fn(Heard) + Send + Sync>) -> Self {
        Self {
            shows: true,
            handle,
            heard,
            started: Instant::now(),
            surfaces: HashMap::new(),
            over: Vec::new(),
            windows: BTreeMap::new(),
            outputs: Vec::new(),
            seat: Seat::default(),
            callbacks: Vec::new(),
            serial: 0,
        }
    }

    pub(crate) fn serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    /// Milliseconds since the display is there.
    pub(crate) fn time(&self) -> u32 {
        let passed = self.started.elapsed().as_millis() % u128::from(u32::MAX);
        u32::try_from(passed).unwrap_or(0)
    }

    pub(crate) fn told(&mut self, window: u32, tell: Tell) {
        match tell {
            Tell::Size(size) => self.resize(window, sound(size)),
            Tell::Pointer(x, y, held) => self.pointer(window, x, y, held),
            Tell::PointerLeft => self.pointer_left(window),
            Tell::Button(button, down, held) => self.button(button, down, held),
            Tell::Wheel(right, down, held) => self.wheel(right, down, held),
            Tell::Key { press, down, held } => self.key(&press, down, held),
            Tell::DragOff => {
                if self.dragged_in() == Some(window) {
                    self.end_drag(false);
                }
            }
            Tell::Focus(focused) => self.focus(window, focused),
            Tell::Clipboard(text) => self.clipboard(text),
            Tell::Closed => {
                if self.dragged_in() == Some(window) {
                    self.end_drag(false);
                }
                self.window_gone(window);
                let before = self.screen();
                let gone = self.windows.remove(&window);
                self.screen_changed(before);
                if let Some(id) = gone.and_then(|window| window.surface) {
                    self.close(&id);
                    self.surface_gone(&id);
                }
            }
        }
    }

    /// Asks the program to close a window.
    fn close(&self, id: &ObjectId) {
        if let Some(Role::Window(_, window)) = self.surfaces.get(id).map(|one| &one.role) {
            window.close();
        }
    }

    fn resize(&mut self, number: u32, size: Size) {
        let before = self.screen();
        if let Some(window) = self.windows.get_mut(&number) {
            if window.size == size {
                return;
            }
            window.size = size;
        } else {
            let mut open = self.surfaces.iter_mut();
            let open = open.find(|(_, one)| one.waits && one.number == number);
            let surface = open.map(|(id, surface)| {
                surface.waits = false;
                surface.was_configured = true;
                id.clone()
            });
            let window = Window {
                size,
                surface,
                is_stale: false,
            };
            self.windows.insert(number, window);
        }
        self.screen_changed(before);
        self.configure_window(number);
    }

    fn screen_changed(&self, before: Size) {
        let now = self.screen();
        if before != now {
            for output in &self.outputs {
                self.describe(output, before.scale != now.scale);
            }
        }
    }

    /// The one screen all windows are on: as large as the largest, and as fine as the finest.
    fn screen(&self) -> Size {
        let least = Size {
            width: 1,
            height: 1,
            scale: 1,
        };
        { self.windows.values() }.fold(least, |all, window| Size {
            width: all.width.max(window.size.width),
            height: all.height.max(window.size.height),
            scale: all.scale.max(window.size.scale),
        })
    }

    pub(crate) fn describe(&self, output: &wl_output::WlOutput, scaled: bool) {
        let Size {
            width,
            height,
            scale,
        } = self.screen();
        let mode = wl_output::Mode::Current | wl_output::Mode::Preferred;
        output.mode(mode, width * scale, height * scale, 60_000);
        if output.version() >= 2 {
            if scaled {
                output.scale(scale);
            }
            output.done();
        }
    }

    /// The surface of the window of a number.
    pub(crate) fn window(&self, number: u32) -> Option<&ObjectId> {
        self.windows.get(&number)?.surface.as_ref()
    }

    /// The window that is this surface.
    fn number(&self, id: &ObjectId) -> Option<u32> {
        let mut windows = self.windows.iter();
        windows
            .find_map(|(number, window)| (window.surface.as_ref() == Some(id)).then_some(*number))
    }

    /// The room for the window a surface is in: a menu is seen only there.
    pub(crate) fn room(&self, id: &ObjectId) -> Option<[i32; 2]> {
        let (number, _) = self.place(id)?;
        let size = self.windows.get(&number)?.size;
        Some([size.width, size.height])
    }

    /// A window fills its room, and so has neither a frame nor a shadow.
    fn configure_window(&mut self, number: u32) {
        let serial = self.serial();
        let Some(window) = self.windows.get(&number) else {
            return;
        };
        let surface = window.surface.as_ref().and_then(|id| self.surfaces.get(id));
        if let Some(Role::Window(surface, toplevel)) = surface.map(|surface| &surface.role) {
            let states = [
                xdg_toplevel::State::Fullscreen,
                xdg_toplevel::State::Activated,
            ];
            let states = states.iter().flat_map(|one| (*one as u32).to_ne_bytes());
            toplevel.configure(window.size.width, window.size.height, states.collect());
            surface.configure(serial);
        }
    }

    /// The window a surface is in is to be seen anew.
    fn stale(&mut self, id: &ObjectId) {
        if let Some((number, _)) = self.place(id)
            && let Some(window) = self.windows.get_mut(&number)
        {
            window.is_stale = true;
        }
    }

    pub(crate) fn entitle(&mut self, id: &ObjectId, title: &str) {
        if let Some(surface) = self.surfaces.get_mut(id)
            && !surface.was_configured
        {
            let number = title.strip_prefix(TITLE);
            surface.number = number.and_then(|number| number.parse().ok()).unwrap_or(0);
        }
    }

    pub(crate) fn add(&mut self, resource: wl_surface::WlSurface) {
        let surface = Surface {
            resource: resource.clone(),
            role: Role::None,
            pending: Pending::default(),
            picture: None,
            scale: 1,
            geometry: None,
            was_configured: false,
            number: 0,
            waits: false,
        };
        self.surfaces.insert(resource.id(), surface);
    }

    pub(crate) fn remove(&mut self, id: &ObjectId) {
        self.unroll(id);
        self.surfaces.remove(id);
    }

    /// The surface is no window, menu or part any more.
    pub(crate) fn unroll(&mut self, id: &ObjectId) {
        self.stale(id);
        if let Some(surface) = self.surfaces.get_mut(id) {
            surface.role = Role::None;
            surface.was_configured = false;
            surface.waits = false;
            surface.picture = None;
        }
        self.over.retain(|one| one != id);
        if let Some(number) = self.number(id)
            && let Some(window) = self.windows.get_mut(&number)
        {
            window.surface = None;
        }
        self.surface_gone(id);
    }

    /// The surface is this from now on, and says what it shows with its next commit.
    pub(crate) fn take_role(&mut self, id: &ObjectId, role: Role) {
        let Some(surface) = self.surfaces.get_mut(id) else {
            return;
        };
        if matches!(role, Role::Menu { .. } | Role::Part { .. }) {
            self.over.retain(|one| one != id);
            self.over.push(id.clone());
        }
        surface.role = role;
    }

    pub(crate) fn put_part(&mut self, id: &ObjectId, to: [i32; 2]) {
        let role = self.surfaces.get_mut(id).map(|surface| &mut surface.role);
        if let Some(Role::Part { at, .. }) = role {
            *at = to;
            self.stale(id);
        }
    }

    /// The menu closes with a press beside it.
    pub(crate) fn grab(&mut self, id: &ObjectId) {
        let role = self.surfaces.get_mut(id).map(|surface| &mut surface.role);
        if let Some(Role::Menu { grabs, .. }) = role {
            *grabs = true;
        }
    }

    /// Where the window of a surface begins, without its shadow.
    pub(crate) fn window_corner(&self, id: &ObjectId) -> [i32; 2] {
        let place = self.place(id).map_or([0, 0], |(_, place)| place);
        let corner = { self.surfaces.get(id) }.map_or([0, 0], Surface::corner);
        [place[0] + corner[0], place[1] + corner[1]]
    }

    fn pending(&mut self, surface: &wl_surface::WlSurface) -> Option<&mut Pending> {
        let surface = self.surfaces.get_mut(&surface.id())?;
        Some(&mut surface.pending)
    }

    /// What a surface says of itself. It counts from the commit on.
    pub(crate) fn say(&mut self, surface: &wl_surface::WlSurface, said: wl_surface::Request) {
        use wl_surface::Request;
        if !self.shows {
            return;
        }
        let Some(pending) = self.pending(surface) else {
            return;
        };
        match said {
            Request::Attach { buffer, x, y } => {
                pending.buffer = Some(buffer);
                self.offset(&surface.id(), [x, y]);
            }
            Request::Damage {
                x,
                y,
                width,
                height,
            } => pending.damage.push([x, y, width, height]),
            Request::DamageBuffer {
                x,
                y,
                width,
                height,
            } => pending.damaged_pixels.push([x, y, width, height]),
            Request::SetBufferScale { scale } => pending.scale = Some(scale.clamp(1, 8)),
            Request::Commit => self.commit(&surface.id()),
            _ => {}
        }
    }

    pub(crate) fn call_back(&mut self, callback: wl_callback::WlCallback) {
        if self.shows {
            self.callbacks.push(callback);
        }
    }

    pub(crate) fn set_geometry(&mut self, id: &ObjectId, part: Part) {
        if let Some(surface) = self.surfaces.get_mut(id) {
            surface.pending.geometry = Some(part);
        }
    }

    fn commit(&mut self, id: &ObjectId) {
        let serial = self.serial();
        let Some(surface) = self.surfaces.get_mut(id) else {
            return;
        };
        let pending = std::mem::take(&mut surface.pending);
        if let Some(scale) = pending.scale {
            surface.scale = scale;
        }
        if pending.geometry.is_some() {
            surface.geometry = pending.geometry;
        }
        let first = !surface.was_configured;
        match &surface.role {
            Role::Window(_, toplevel) if first => {
                let number = surface.number;
                match self.windows.get_mut(&number) {
                    None => surface.waits = true,
                    // A second one of its number is let in nowhere.
                    Some(window) if window.surface.is_some() => toplevel.close(),
                    Some(window) => {
                        window.surface = Some(id.clone());
                        surface.was_configured = true;
                        self.configure_window(number);
                    }
                }
                return;
            }
            Role::Menu {
                surface: xdg,
                popup,
                at,
                size,
                ..
            } if first => {
                popup.configure(at[0], at[1], size[0], size[1]);
                xdg.configure(serial);
                surface.was_configured = true;
                return;
            }
            _ => {}
        }
        match pending.buffer {
            Some(Some(buffer)) => {
                let scale = surface.scale;
                let whole = |side: i32| side.saturating_mul(scale);
                let mut parts = pending.damaged_pixels;
                parts.extend(pending.damage.iter().map(|part| part.map(whole)));
                let was_there = surface.picture.is_some();
                if let Some(of) = buffer.data::<Buffer>()
                    && let Err(error) = show(&mut surface.picture, of, &parts)
                {
                    eprintln!("talia: a picture of the web engine is lost: {error}");
                }
                // It is copied, so the program may draw in it again.
                buffer.release();
                if !was_there {
                    for output in &self.outputs {
                        surface.resource.enter(output);
                    }
                }
            }
            Some(None) => surface.picture = None,
            None => {}
        }
        self.stale(id);
        self.surface_changed();
    }

    /// Whether the program or the app waits for the next picture.
    pub(crate) fn waits_for_picture(&self) -> bool {
        !self.callbacks.is_empty() || self.windows.values().any(|window| window.is_stale)
    }

    /// The windows that changed; the program is told that it may draw again.
    pub(crate) fn pictures(&mut self) -> Vec<(u32, Picture)> {
        let time = self.time();
        for callback in self.callbacks.drain(..) {
            callback.done(time);
        }
        let windows = self.windows.iter_mut();
        let stale: Vec<u32> = windows
            .filter_map(|(number, window)| std::mem::take(&mut window.is_stale).then_some(*number))
            .collect();
        let whole = stale.into_iter();
        whole
            .filter_map(|number| Some((number, self.picture(number)?)))
            .collect()
    }

    /// A window with everything that lies over it.
    fn picture(&self, number: u32) -> Option<Picture> {
        let window = self.surfaces.get(self.window(number)?)?;
        let mut whole = window.picture.clone()?;
        let scale = window.scale;
        for id in &self.over {
            let Some(surface) = self.surfaces.get(id) else {
                continue;
            };
            let (Some((of, at)), Some(picture)) = (self.place(id), &surface.picture) else {
                continue;
            };
            if of != number {
                continue;
            }
            let [x, y] = at.map(|side| side.saturating_mul(scale));
            if surface.scale == scale {
                whole.lay(picture, x, y);
            } else {
                whole.lay(&picture.sized(surface.scale, scale), x, y);
            }
        }
        Some(whole)
    }

    /// The number of the window a surface is in, and where its corner is there. None for one that is
    /// in none.
    pub(crate) fn place(&self, id: &ObjectId) -> Option<(u32, [i32; 2])> {
        let (mut id, mut place) = (id, [0, 0]);
        // Nothing stands in itself; a program that says so gets no picture.
        for _ in 0..16 {
            if let Some(number) = self.number(id) {
                return Some((number, place));
            }
            let surface = self.surfaces.get(id)?;
            let (parent, at) = match &surface.role {
                Role::Part { parent, at } => (parent, *at),
                Role::Menu { parent, at, .. } => {
                    let own = surface.corner();
                    let of = self.surfaces.get(parent)?.corner();
                    (parent, [at[0] + of[0] - own[0], at[1] + of[1] - own[1]])
                }
                Role::None | Role::Window(..) => return None,
            };
            place = [
                place[0].saturating_add(at[0]),
                place[1].saturating_add(at[1]),
            ];
            id = parent;
        }
        None
    }

    /// The topmost surface at a place of a window, and the place in it.
    pub(crate) fn at(&self, window: u32, x: f64, y: f64) -> Option<(ObjectId, f64, f64)> {
        let over = self.over.iter().rev().chain(self.window(window));
        over.filter_map(|id| {
            let surface = self.surfaces.get(id)?;
            surface.picture.as_ref()?;
            if self.is_dragged(id) {
                return None;
            }
            let (of, [left, top]) = self.place(id)?;
            if of != window {
                return None;
            }
            let (x, y) = (x - f64::from(left), y - f64::from(top));
            let [width, height] = surface.size();
            let [from_x, from_y, wide, tall] = match (&surface.role, surface.geometry) {
                (Role::Menu { .. }, Some(part)) => part,
                _ => [0, 0, width, height],
            };
            let is_in = |at: f64, from: i32, size: i32| {
                at >= f64::from(from) && at < f64::from(from.saturating_add(size))
            };
            (is_in(x, from_x, wide) && is_in(y, from_y, tall)).then(|| (id.clone(), x, y))
        })
        .next()
    }
}

fn sound(size: Size) -> Size {
    let scale = size.scale.clamp(1, 4);
    Size {
        width: size.width.clamp(1, LONGEST / scale),
        height: size.height.clamp(1, LONGEST / scale),
        scale,
    }
}

/// Brings a surface's picture to what the buffer says, of which only `parts` are new. One that is too large, as
/// a long thing of a page that is dragged, is not shown.
fn show(picture: &mut Option<Picture>, buffer: &Buffer, parts: &[Part]) -> io::Result<()> {
    if buffer.width.max(buffer.height) > LONGEST {
        *picture = None;
        return Ok(());
    }
    let side = |side: i32| u32::try_from(side).unwrap_or(0);
    let (width, height) = (side(buffer.width), side(buffer.height));
    let is_same = |one: &Picture| one.width == width && one.height == height;
    if let Some(picture) = picture.as_mut().filter(|one| is_same(one)) {
        return { parts.iter() }.try_for_each(|part| buffer.read(picture, *part));
    }
    let mut new = Picture::new(width, height);
    buffer.read(&mut new, [0, 0, buffer.width, buffer.height])?;
    *picture = Some(new);
    Ok(())
}
