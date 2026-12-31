//! talia, new: what a window that the processor draws needs before its first video, made ready
//! beside the thread that draws (`linux::handover`).

use std::sync::atomic::Ordering;
use std::time::Duration;

use rune_image::{ImageFilter, Pixels, SurfaceFit, SurfacePlace};

use crate::native_surface::{
    ByteFrame, ColorGamut, ColorInfo, Format, Matrix, NativeSurface, SurfaceDraw, Transfer,
};
use crate::pixels::ImageAtlas;
use crate::render::{Gpu, Instance, KIND_IMAGE, NO_CLIP, Renderer};

/// A driver that takes longer than this is not waited for.
const MOST: Duration = Duration::from_secs(20);

/// No powers of two: Mesa may make a program of its own for a texture that has them.
const SIZE: (u32, u32) = (18, 10);

/// Mesa's software driver compiles a program when it first draws with it, and holds the whole
/// device meanwhile: a window that took the GPU over then stood still for seconds. So this waits
/// for `warm_frame_prepared`, and where the app shows a video it also draws a picture and a film
/// once, which that frame leaves out. With a renderer of its own, so that nothing of it stays in
/// the window's; the driver keeps the programs.
pub(crate) fn warm_film(gpu: &Gpu, format: rune_gpu::TextureFormat, srgb: bool) {
    if crate::el::used::USED_VIDEO.load(Ordering::Relaxed)
        && let Ok(mut renderer) = Renderer::try_new(&gpu.device, format)
    {
        renderer.set_srgb_blend(srgb);
        draw(gpu, &mut renderer, format);
    }
    let wait = rune_gpu::PollType::Wait { submission_index: None, timeout: Some(MOST) };
    rune_gpu::health::poll(&gpu.device, wait).ok();
}

fn draw(gpu: &Gpu, renderer: &mut Renderer, format: rune_gpu::TextureFormat) {
    let (width, height) = SIZE;
    let size = [width as f32, height as f32];
    let rect = [0.0, 0.0, size[0], size[1]];
    let bytes = (width * height) as usize;
    let mut images = ImageAtlas::default();
    let mut instances = Vec::new();
    if rune_core::render_used::image_used() {
        let grey = Pixels::from_rgba(width, height, [128, 128, 128, 255].repeat(bytes));
        if let Some(placed) = images.place(&grey, size) {
            instances.push(Instance {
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
        before_instance: instances.len() as u32,
        rect,
        radii: [0.0; 4],
        clip: NO_CLIP,
        fade: [0; 4],
        opacity: 1.0,
    };
    let target = gpu.device.create_texture(&rune_gpu::TextureDescriptor {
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
    renderer.upload_images(&gpu.device, &gpu.queue, &mut images);
    renderer.prepare_surfaces(&gpu.device, &gpu.queue, &[film], SIZE);
    renderer.prepare_ui(&gpu.device, &gpu.queue, &mut atlas, &instances, SIZE);
    let mut enc = gpu.device.create_command_encoder(&Default::default());
    renderer.draw(&mut enc, &view, [0.0; 4]);
    renderer.submit(&gpu.queue, enc);
}
