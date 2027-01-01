//! Synchronous, silent GStreamer still-frame decoder for Linux headless (`Clock::Virtual`)
//! `probe` and `decode`.

use super::super::{Kind, MediaSource, Meta};
use super::abi::{GstState, GstStateChange, gst_api};
use super::ffi::{BusEvent, GstCapsRef, GstElementRef};
use super::pipeline::{GstPipeline, POLL_NS};
use super::state::{
    GST_SECOND, normalize_duration_ns, resolve_source_for_open, sanitize_time, secs_to_gst_ns,
};
use crate::native_surface::{ByteFrame, ColorGamut, Transfer};
use std::ffi::CStr;
use std::time::Duration;

/// Maximum time headless `probe` / `decode` waits for GStreamer preroll or seek completion.
const STILL_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum frames scanned forward in headless `decode_at` before stopping.
const MAX_STILL_SCAN: usize = 512;

/// Synchronous, silent GStreamer decoder for headless (`Clock::Virtual`) runs.
pub(super) struct StillDecoder {
    pipe: GstPipeline,
    current: Option<(f64, ByteFrame)>,
    next: Option<(f64, ByteFrame)>,
}

impl StillDecoder {
    pub(super) fn open(
        source: &MediaSource,
        headers: &[(String, String)],
        kind: Kind,
    ) -> Result<(Option<Self>, Meta), String> {
        let api = gst_api()?;
        let resolved = resolve_source_for_open(source, headers)?;
        let pipe = GstPipeline::build(api, &resolved, headers, kind, true)?;
        if pipe.playbin().set_state(GstState::Paused) == GstStateChange::Failure {
            let mut msg = "failed to open media with GStreamer".to_owned();
            while let Some(ev) = pipe.bus().pop() {
                if let BusEvent::Error { message, .. } = ev {
                    msg = message;
                    break;
                }
            }
            return Err(msg);
        }

        let start = rune_core::time::now();
        let mut stream_has_audio = None;
        loop {
            if start.elapsed() > STILL_TIMEOUT {
                return Err("timed out waiting for GStreamer preroll".into());
            }
            if let Some(ev) = pipe.bus().timed_pop(POLL_NS) {
                match ev {
                    BusEvent::AsyncDone => break,
                    BusEvent::Error { message, .. } => return Err(message),
                    BusEvent::StreamCollection { has_audio, .. } => stream_has_audio = Some(has_audio),
                    _ => {}
                }
            }
        }

        let duration = normalize_duration_ns(pipe.playbin().query_duration_ns());
        let sound = pipe.detect_has_audio(kind, stream_has_audio);
        if kind == Kind::Audio {
            return Ok((None, Meta { duration, size: None, frame: None, sound: true }));
        }

        let sink = pipe
            .appsink
            .as_ref()
            .ok_or_else(|| "missing GStreamer video appsink".to_owned())?;
        let sample = sink
            .appsink_try_pull_preroll(GST_SECOND)
            .ok_or_else(|| "GStreamer did not produce a preroll video frame".to_owned())?;
        let (frame, caps, pts) = sample.unpack()?;
        let meta = Meta {
            duration,
            size: Some((caps.width, caps.height)),
            frame: caps.frame_duration,
            sound,
        };
        let still = Self {
            pipe,
            current: Some((sanitize_time(pts.unwrap_or(0.0)), frame)),
            next: None,
        };
        Ok((Some(still), meta))
    }

    pub(super) fn decode_at(&mut self, at: f64) -> Result<(ByteFrame, f64), String> {
        let at = sanitize_time(at);
        let shows = |t: f64| t <= at + 1e-6;
        let reads_on = self.current.as_ref().is_some_and(|(t, _)| shows(*t) && at - *t < 1.0);
        if !reads_on {
            if !self.pipe.playbin().seek(1.0, secs_to_gst_ns(at), true) {
                return Err("GStreamer seek failed".into());
            }
            self.wait_async_done()?;
            self.current = None;
            self.next = None;
        }
        if let Some((t, _)) = &self.next {
            if !shows(*t) {
                return self
                    .current
                    .as_ref()
                    .map(|(t, f)| (clone_byte_frame(f), *t))
                    .ok_or_else(|| "no video frame at that time".to_owned());
            }
            self.current = self.next.take();
        }
        if self.current.is_none()
            && let Some(sink) = &self.pipe.appsink
            && let Some(sample) = sink.appsink_try_pull_preroll(GST_SECOND)
        {
            let (frame, _, pts) = sample.unpack()?;
            self.current = Some((sanitize_time(pts.unwrap_or(at)), frame));
        }
        if self.current.as_ref().is_some_and(|(t, _)| shows(*t)) {
            let _state = self.pipe.playbin().set_state(GstState::Playing);
            self.scan_until(at)?;
            let _state = self.pipe.playbin().set_state(GstState::Paused);
        }
        self.current
            .as_ref()
            .map(|(t, f)| (clone_byte_frame(f), *t))
            .ok_or_else(|| "no video frame at that time".to_owned())
    }

    fn wait_async_done(&self) -> Result<(), String> {
        let start = rune_core::time::now();
        loop {
            if start.elapsed() > STILL_TIMEOUT {
                return Err("timed out waiting for GStreamer seek".into());
            }
            if let Some(ev) = self.pipe.bus().timed_pop(POLL_NS) {
                match ev {
                    BusEvent::AsyncDone => return Ok(()),
                    BusEvent::Error { message, .. } => return Err(message),
                    _ => {}
                }
            }
        }
    }

    fn scan_until(&mut self, max_time: f64) -> Result<(), String> {
        let shows = |t: f64| t <= max_time + 1e-6;
        let sink = self
            .pipe
            .appsink
            .as_ref()
            .ok_or_else(|| "missing GStreamer video appsink".to_owned())?;
        for _ in 0..MAX_STILL_SCAN {
            while let Some(ev) = self.pipe.bus().pop() {
                match ev {
                    BusEvent::Error { message, .. } => return Err(message),
                    BusEvent::Eos => return Ok(()),
                    _ => {}
                }
            }
            let Some(sample) = sink.appsink_try_pull_sample(250_000_000) else {
                break;
            };
            let (frame, _, pts) = sample.unpack()?;
            let t = sanitize_time(pts.unwrap_or(max_time));
            if !shows(t) && self.current.is_some() {
                self.next = Some((t, frame));
                break;
            }
            self.current = Some((t, frame));
        }
        Ok(())
    }
}

fn clone_byte_frame(f: &ByteFrame) -> ByteFrame {
    ByteFrame {
        width: f.width,
        height: f.height,
        format: f.format,
        color: f.color,
        planes: f.planes.clone(),
    }
}

/// talia: what [`first_picture`] reads of a video.
pub struct FirstPicture {
    /// No smaller than it is shown, and less than twice as wide and as high as that.
    pub pixels: rune_image::Pixels,
    /// The video's own.
    pub size: (u32, u32),
    /// Its seconds, where the file says.
    pub duration: Option<f64>,
    pub has_sound: bool,
}

/// talia: whether `GStreamer` is there. The first time it looks through its plugins and keeps the
/// list on the disk, for every program of this user.
pub fn has_players() -> bool {
    gst_api().is_ok()
}

/// talia: what most videos with this ending are made of: who takes the file apart, and its pictures.
fn made_of(ending: &str) -> Option<(&'static CStr, &'static CStr)> {
    match ending.to_ascii_lowercase().as_str() {
        "mp4" | "m4v" | "mov" => Some((c"qtdemux", c"video/x-h264")),
        "mkv" => Some((c"matroskademux", c"video/x-h264")),
        "webm" => Some((c"matroskademux", c"video/x-vp9")),
        _ => None,
    }
}

/// talia: loads what [`first_picture`] needs of `GStreamer` for a file with this ending, while the
/// file is still on its way: the first time that takes longer than to decode the picture. What is
/// wrong with it, `first_picture` says. A file with other pictures in it has its decoder loaded then.
pub fn gets_ready(ending: &str) {
    let Some((demuxer, pictures)) = made_of(ending) else { return };
    let Ok(api) = gst_api() else { return };
    for name in [c"playbin3", c"appsrc", c"appsink", demuxer, c"videoconvert"] {
        let _loaded = GstElementRef::make(api, name);
    }
    if let Ok(caps) = GstCapsRef::from_str(api, pictures) {
        caps.load_decoder();
    }
}

/// talia: a video with larger pictures than this many pixels is left to the player: a small file can
/// say that it has pictures that take a gigabyte.
const MOST_PIXELS: u64 = 4096 * 4096;

fn is_too_large((width, height): (u32, u32)) -> bool {
    u64::from(width) * u64::from(height) > MOST_PIXELS
}

/// talia: the player brings light that a screen does not have, and colours of a wider range, into what
/// the window shows. That is not done here, and the colours would jump when the film begins.
fn is_for_the_player(transfer: Transfer, gamut: ColorGamut) -> bool {
    !matches!(transfer, Transfer::Bt709 | Transfer::Srgb) || gamut != ColorGamut::Srgb
}

/// talia: how many pixels of a picture of `size`, across and down, are one of what is kept of it,
/// so that it is not smaller than shown in a room of `most`.
fn shrinks_by((width, height): (u32, u32), most: (u32, u32)) -> u32 {
    (width / most.0.max(1)).max(height / most.1.max(1)).max(1)
}

/// talia: each `by` times `by` pixels of four bytes as one, the mean of them. What is left over at the
/// right and at the bottom is one too.
fn shrunk(bytes: &[u8], width: u32, height: u32, by: u32) -> (u32, u32, Vec<u8>) {
    let (across, down) = (width.div_ceil(by), height.div_ceil(by));
    let mut small = Vec::with_capacity(across as usize * down as usize * 4);
    let row = width as usize * 4;
    let mut sums = vec![[0_u32; 5]; across as usize];
    for rows in bytes.chunks(row * by as usize) {
        sums.fill([0; 5]);
        for row in rows.chunks_exact(row) {
            for (sum, group) in sums.iter_mut().zip(row.chunks(by as usize * 4)) {
                for px in group.chunks_exact(4) {
                    for (sum, value) in sum.iter_mut().zip(px) {
                        *sum += u32::from(*value);
                    }
                    sum[4] += 1;
                }
            }
        }
        for [r, g, b, a, count] in &sums {
            let mean = |sum: &u32| ((sum + count / 2) / count.max(&1)) as u8;
            small.extend([r, g, b, a].map(mean));
        }
    }
    (across, down, small)
}

/// talia: a video's value as the player shows it: that takes the curve of BT.709 off and puts the
/// one of sRGB on (`video.wgsl`), GStreamer leaves it as it is.
fn shown_by_player(value: u8) -> u8 {
    let value = f32::from(value) / 255.0;
    let light = if value < 0.081 { value / 4.5 } else { ((value + 0.099) / 1.099).powf(1.0 / 0.45) };
    let shown = if light <= 0.0031308 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 };
    (shown * 255.0).round() as u8
}

/// talia: a video's first picture, for the processor to draw: no player is made for it, and nothing
/// needs a graphics chip. Blocks until it is there, `wanted` says no, or it cannot be had. A
/// [`MediaSource::Stream`] is read only where the picture is: also when the index is at its end. It is
/// shown in at most so many pixels (`most`), across and down.
pub fn first_picture(
    source: &MediaSource,
    most: (u32, u32),
    wanted: &dyn Fn() -> bool,
) -> Result<FirstPicture, String> {
    let api = gst_api()?;
    let resolved = resolve_source_for_open(source, &[])?;
    let pipe = GstPipeline::build(api, &resolved, &[], Kind::Video, true)?;
    let sink = (pipe.appsink.as_ref()).ok_or_else(|| "missing GStreamer video appsink".to_owned())?;
    let caps = GstCapsRef::from_str(api, c"video/x-raw,format=(string)RGBA")?;
    sink.appsink_configure(&caps, false, false, 1);
    pipe.playbin().connect_one_picture_at_a_time();
    // One that fails says why on the bus.
    let _change = pipe.playbin().set_state(GstState::Paused);
    let mut has_sound = None;
    loop {
        if !wanted() {
            return Err("nobody wants it any more".into());
        }
        match pipe.bus().timed_pop(POLL_NS) {
            Some(BusEvent::AsyncDone) => break,
            Some(BusEvent::Error { message, .. }) => return Err(message),
            Some(BusEvent::Eos) => return Err("it ends before its first picture".into()),
            Some(BusEvent::StreamCollection { has_audio, size }) => {
                has_sound = Some(has_audio);
                if size.is_some_and(is_too_large) {
                    return Err("its pictures are too large".into());
                }
            }
            _ => {}
        }
    }
    let sample = sink
        .appsink_try_pull_preroll(GST_SECOND)
        .ok_or_else(|| "GStreamer did not produce a first picture".to_owned())?;
    let (frame, caps, _) = sample.unpack()?;
    drop(sample);
    let size = (caps.width, caps.height);
    if is_too_large(size) {
        return Err("its pictures are too large".into());
    }
    if caps.has_colorimetry && is_for_the_player(caps.color.transfer, caps.color.gamut) {
        return Err("its colours are for the player".into());
    }
    // A file that does not say is taken for BT.709, by the player too.
    let video_curve = !caps.has_colorimetry || caps.color.transfer == Transfer::Bt709;
    let shown: [u8; 256] = std::array::from_fn(|value| {
        let value = value as u8;
        if video_curve { shown_by_player(value) } else { value }
    });
    let ByteFrame { width, height, planes: [bytes, _], .. } = frame;
    let by = shrinks_by(size, most);
    let (width, height, mut bytes) =
        if by > 1 { shrunk(&bytes, width, height, by) } else { (width, height, bytes) };
    // It was RGBA and is BGRA now, as all that is packed here.
    for px in bytes.chunks_exact_mut(4) {
        px.swap(0, 2);
        for value in &mut px[..3] {
            *value = shown[usize::from(*value)];
        }
        px[3] = 255;
    }
    let duration = normalize_duration_ns(pipe.playbin().query_duration_ns());
    Ok(FirstPicture {
        pixels: rune_image::Pixels::from_rgba(width, height, bytes),
        size,
        duration: (duration.is_finite() && duration > 0.0).then_some(duration),
        has_sound: pipe.detect_has_audio(Kind::Video, has_sound),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_kept_as_small_as_it_is_shown_and_never_smaller() {
        assert_eq!(shrinks_by((1920, 1080), (480, 360)), 4);
        assert_eq!(shrinks_by((1280, 720), (480, 360)), 2);
        assert_eq!(shrinks_by((1080, 1920), (480, 360)), 5);
        assert_eq!(shrinks_by((1920, 1080), (960, 720)), 2);
        assert_eq!(shrinks_by((320, 240), (480, 360)), 1);
        assert_eq!(shrinks_by((320, 240), (0, 0)), 320);
    }

    #[test]
    fn each_pixel_is_the_mean_of_those_it_stands_for() {
        // Three across and three down: at the right and at the bottom some are left over.
        let bytes: Vec<u8> = (0..9).flat_map(|at| [at * 10, 0, 100, 255]).collect();
        let (width, height, small) = shrunk(&bytes, 3, 3, 2);
        assert_eq!((width, height), (2, 2));
        let red: Vec<u8> = small.chunks_exact(4).map(|px| px[0]).collect();
        assert_eq!(red, [20, 35, 65, 80]);
        assert!(small.chunks_exact(4).all(|px| px[1..] == [0, 100, 255]));
    }

    #[test]
    fn what_a_file_is_made_of_is_known_by_its_ending() {
        assert_eq!(made_of("MP4"), Some((c"qtdemux", c"video/x-h264")));
        assert_eq!(made_of("webm"), Some((c"matroskademux", c"video/x-vp9")));
        assert_eq!((made_of(""), made_of("m3u8")), (None, None));
    }

    #[test]
    fn light_and_colours_that_only_the_player_maps_are_refused() {
        for transfer in [Transfer::Bt709, Transfer::Srgb] {
            assert!(!is_for_the_player(transfer, ColorGamut::Srgb));
            assert!(is_for_the_player(transfer, ColorGamut::Bt2020));
        }
        for transfer in [Transfer::Pq, Transfer::Hlg, Transfer::Linear] {
            assert!(is_for_the_player(transfer, ColorGamut::Srgb));
        }
    }

    #[test]
    fn a_picture_that_would_take_a_gigabyte_is_refused() {
        assert!(!is_too_large((3840, 2160)) && !is_too_large((4096, 4096)));
        assert!(is_too_large((16_384, 16_384)) && is_too_large((u32::MAX, u32::MAX)));
    }
}
