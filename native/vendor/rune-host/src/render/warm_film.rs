//! talia, new: what a window that the processor draws needs before its first video, made ready
//! beside the thread that draws (`linux::handover`).

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use rune_gpu::{Device, Queue, TextureFormat};
use rune_image::{ImageFilter, Pixels, SurfaceFit, SurfacePlace};
use rune_render_core::MIN_COMPACT_GLYPH_RUN;

use crate::native_surface::{
    ByteFrame, ColorGamut, ColorInfo, Format, Matrix, NativeSurface, SurfaceDraw, Transfer,
};
use crate::pixels::ImageAtlas;
use crate::render::{Gpu, Instance, KIND_IMAGE, Kind, NO_CLIP, Renderer};

/// A driver that takes longer than this is not waited for.
const MOST: Duration = Duration::from_secs(20);

/// No powers of two: Mesa may make a program of its own for a texture that has them.
const SIZE: (u32, u32) = (18, 10);

/// So many of the window's letters are drawn.
const LETTERS: usize = 32;

/// How long the building of their program may take.
const BUILDING: Duration = Duration::from_secs(3);

/// Mesa's software driver compiles a program when it first draws with it, one after another and
/// holding the whole device: a window that took the GPU over then stood still for seconds. So the
/// window waits until `warm_frame_prepared`'s frame is drawn, and where the app shows a video also
/// what that frame leaves out: a picture, a film, and rows of text, whose program Rune otherwise
/// builds after the window's first frame.
///
/// Begun before that frame: text and film are drawn on a device of their own beside it. What it
/// compiles goes into Mesa's cache, where [`WarmFilm::finish`] finds it, so that the film does not
/// wait for the sum of both.
pub(crate) struct WarmFilm {
    /// Says nothing and ends with that thread.
    beside: Option<Receiver<()>>,
    letters: Letters,
}

/// The window's letters, those that fade out at an edge apart: they have another program.
#[derive(Clone)]
struct Letters([Vec<Instance>; 2]);

impl Letters {
    fn of(shown: &[Instance]) -> Self {
        Self([false, true].map(|fading| {
            let one = |i: &&Instance| {
                i.kind() == Some(Kind::Glyph) && i.radii[3] == 0.0 && (i.fade != [0; 4]) == fading
            };
            let mut row: Vec<_> = shown.iter().filter(one).take(LETTERS).copied().collect();
            // Fewer are drawn with the program that the window's own frame compiles.
            if row.len() < MIN_COMPACT_GLYPH_RUN {
                row.clear();
            }
            for i in &mut row {
                *i = i.with_spatial_id(0);
                i.rect = [0.0, 0.0, 8.0, 8.0];
                i.clip = NO_CLIP;
            }
            row
        }))
    }
}

impl WarmFilm {
    /// `shown` is what the window shows.
    pub(crate) fn begin(gpu: &Gpu, format: TextureFormat, srgb: bool, shown: &[Instance]) -> Self {
        let letters = Letters::of(shown);
        let (adapter, mine) = (gpu.adapter.clone(), letters.clone());
        let (ends, ended) = channel::<()>();
        let work = move || {
            let _ends = ends;
            if let Ok((device, queue)) = Gpu::device_on(&adapter, rune_gpu::Features::empty()) {
                draw(&device, &queue, format, srgb, &mine, false);
            }
        };
        let films = crate::el::used::USED_VIDEO.load(Ordering::Relaxed);
        let thread = || std::thread::Builder::new().name("talia-warm-film".into()).spawn(work).ok();
        Self { beside: films.then(thread).flatten().map(|_| ended), letters }
    }

    /// All of it once more on the window's device, which has it from the cache now.
    pub(crate) fn finish(self, gpu: &Gpu, format: TextureFormat, srgb: bool) {
        match self.beside {
            // A driver that hangs in there: the window has its own frame, and goes on with that.
            Some(beside) if beside.recv_timeout(MOST) == Err(RecvTimeoutError::Timeout) => {
                wait(&gpu.device);
            }
            Some(_) => {
                draw(&gpu.device, &gpu.queue, format, srgb, &self.letters, true);
            }
            None => wait(&gpu.device),
        }
    }
}

fn wait(device: &Device) {
    let all = rune_gpu::PollType::Wait { submission_index: None, timeout: Some(MOST) };
    rune_gpu::health::poll(device, all).ok();
}

/// With a renderer of its own, so that nothing of it stays in the window's. Without `picture` it
/// uses none of what the window's own frame compiles.
fn draw(device: &Device, queue: &Queue, format: TextureFormat, srgb: bool, letters: &Letters, picture: bool) {
    let Ok(mut renderer) = Renderer::try_new(device, format) else { return };
    renderer.set_srgb_blend(srgb);
    let (width, height) = SIZE;
    let size = [width as f32, height as f32];
    let rect = [0.0, 0.0, size[0], size[1]];
    let bytes = (width * height) as usize;
    let mut images = ImageAtlas::default();
    let [mut first, fading] = letters.0.clone();
    if picture && rune_core::render_used::image_used() {
        let grey = Pixels::from_rgba(width, height, [128, 128, 128, 255].repeat(bytes));
        if let Some(placed) = images.place(&grey, size) {
            first.push(Instance {
                rect,
                params: [placed.page as f32, KIND_IMAGE, 0.0, 1.0],
                uv: placed.rect.map(|at| at as f32),
                clip: NO_CLIP,
                ..bytemuck::Zeroable::zeroed()
            });
        }
    }
    // As the decoder hands over a usual video (`rune-media-av`, `video/linux/caps.rs`): two planes
    // in memory. The one program of all films reads the other formats and colours from its uniforms.
    let surface = NativeSurface::new();
    let film = ByteFrame {
        width,
        height,
        format: Format::Nv12Video,
        color: ColorInfo {
            matrix: Matrix::Bt709,
            transfer: Transfer::Bt709,
            gamut: ColorGamut::Srgb,
        },
        planes: [vec![128; bytes], vec![128; bytes / 2]],
    };
    if surface.push_bytes(film, 1).is_err() {
        return;
    }
    let film = SurfaceDraw {
        surface,
        fit: SurfaceFit::Fit,
        place: SurfacePlace::CENTRED,
        filter: ImageFilter::Linear,
        before_instance: first.len() as u32,
        rect,
        radii: [0.0; 4],
        clip: NO_CLIP,
        fade: [0; 4],
        opacity: 1.0,
    };
    let target = device.create_texture(&rune_gpu::TextureDescriptor {
        label: Some("talia warm film"),
        size: rune_gpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: rune_gpu::TextureDimension::D2,
        format,
        usage: rune_gpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut atlas = crate::text::Atlas::new();
    super::facade::surface_backend::ensure_surface_backend_hooks();
    renderer.upload_images(device, queue, &mut images);
    let (built, ready) = std::sync::mpsc::channel();
    let wake = rune_core::live::Wake::new(std::sync::Arc::new(move || drop(built.send(()))));
    renderer.set_frame_wake(&wake);
    renderer.note_first_frame_submitted();
    let mut text = false;
    for (instances, films) in [(first, &[film][..]), (fading, &[][..])] {
        if instances.is_empty() && films.is_empty() {
            continue;
        }
        renderer.prepare_surfaces(device, queue, films, SIZE);
        renderer.prepare_ui(device, queue, &mut atlas, &instances, SIZE);
        // The first rows of text only begin to build its program, and are prepared again with it.
        if !text && instances.iter().any(|i| i.kind() == Some(Kind::Glyph)) {
            text = true;
            if ready.recv_timeout(BUILDING).is_ok() {
                renderer.prepare_ui(device, queue, &mut atlas, &instances, SIZE);
            }
        }
        let mut enc = device.create_command_encoder(&Default::default());
        renderer.draw(&mut enc, &view, [0.0; 4]);
        renderer.submit(queue, enc);
    }
    wait(device);
}
