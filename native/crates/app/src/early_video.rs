//! On Linux the first video of an app that was just started waited for two things that need no
//! video: `GStreamer` looks through its plugins, and where the processor draws the window Rune
//! makes its renderer for a graphics chip in software, which only a video needs. Both are done on
//! threads of their own once the start is over.

use std::sync::Arc;
use std::time::Duration;

use rune::media::MediaStream;
use rune::{MediaSource, Player, RenderTier};

/// From when it is known who draws the window, so that the start itself is not slowed down.
const AFTER: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct EarlyVideo {
    begun: bool,
}

/// What a computer needs before its first video.
#[derive(Debug, PartialEq, Eq)]
pub struct Needs {
    renderer: bool,
}

impl EarlyVideo {
    /// Asked at each frame that was drawn: says it once, as soon as `tier` is known.
    pub fn due(&mut self, tier: Option<RenderTier>) -> Option<Needs> {
        let tier = tier.filter(|_| !self.begun)?;
        self.begun = true;
        Some(Needs {
            // With a graphics chip the window has that renderer already.
            renderer: tier == RenderTier::SoftwareCpu,
        })
    }
}

impl Needs {
    pub fn prepare(self) {
        let prepare = move || {
            std::thread::sleep(AFTER);
            // Rune starts `GStreamer` for its first player, on that player's thread, before it finds
            // that these bytes are no video, and keeps it. This player has no sound to open.
            let bytes: Arc<[u8]> = Arc::from(&b"no video"[..]);
            let stream = MediaStream::from_bytes(bytes, "video/mp4", "mp4");
            Player::video_only(MediaSource::Stream(stream)).preload();
            if self.renderer {
                // Goes after half a minute when no video wants it. What was compiled stays on the disk.
                rune::warm_gpu(rune::gpu::Features::empty());
            }
        };
        // Without this thread the first video does it.
        drop(
            std::thread::Builder::new()
                .name("early-video".into())
                .spawn(prepare),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_prepared_before_it_is_known_who_draws_and_then_once() {
        let mut early = EarlyVideo::default();
        assert_eq!(early.due(None), None);
        assert_eq!(
            early.due(Some(RenderTier::SoftwareCpu)),
            Some(Needs { renderer: true })
        );
        assert_eq!(early.due(Some(RenderTier::SoftwareCpu)), None);
        assert_eq!(early.due(Some(RenderTier::SoftwareGpu)), None);
    }

    #[test]
    fn a_window_that_a_graphics_chip_draws_needs_no_second_renderer() {
        for tier in [RenderTier::HardwareGpu, RenderTier::SoftwareGpu] {
            assert_eq!(
                EarlyVideo::default().due(Some(tier)),
                Some(Needs { renderer: false })
            );
        }
    }
}
