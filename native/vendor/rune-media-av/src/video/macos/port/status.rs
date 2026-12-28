use super::super::asset;
use super::super::playback::{self, PlaybackCheck, PlaybackFloor, StallAction, StallSample};
use super::{Av, start_native_playback};
use crate::video::Kind;
use crate::video::turn::Port;
use rune_objc::av_foundation::AVPlayerTimeControlStatus;
use rune_core::time::Instant;
use std::sync::atomic::Ordering;

impl Av<'_> {
    /// Expires a `pending_seek` that has outlived `SEEK_SETTLE_TIMEOUT` and launches any deferred
    /// playback rate so a dropped completion handler cannot leave the player paused forever.
    ///
    /// talia: a video from an address has more time (`REMOTE_SEEK_TIMEOUT`, and `DRY_PATIENCE` for the
    /// seek that only asks again), and is not started then: `playback_stopped` does it when it is there.
    pub(super) fn expire_seek_if_due(&mut self, now: Instant) {
        let remote_video = self.shared.kind == Kind::Video && !self.player().is_local;
        let timeout = match (remote_video, self.player().dry) {
            (false, _) => playback::SEEK_SETTLE_TIMEOUT,
            (true, None) => playback::REMOTE_SEEK_TIMEOUT,
            (true, Some(_)) => playback::DRY_PATIENCE,
        };
        let Some(expired) = playback::expire_pending_seek(&mut self.player().pending_seek, now, timeout) else {
            return;
        };
        let current = self.current();
        let floor = if expired.exact { expired.floor } else { current.max(0.0) };
        let resume = {
            let p = self.player();
            p.playback_floor = PlaybackFloor::new(floor, true);
            p.last_raw_item_time = None;
            (expired.play_after.is_some() && p.desired_rate > 0.0 && !remote_video).then(|| {
                p.last_resume = Some(now);
                p.stalls.note_start(floor.max(current), now);
                (p.desired_rate, p.is_local)
            })
        };
        if let Some((rate, is_local)) = resume {
            start_native_playback(&self.objects().player, rate, is_local);
        }
    }

    pub(super) fn playback_stopped(&mut self) -> bool {
        let now = rune_core::time::now();
        self.expire_seek_if_due(now);
        if self.native.player.as_ref().is_some_and(|p| p.pending_seek.is_some()) {
            return false;
        }
        let (waiting, paused, rate, ended, current, duration) = {
            let o = self.objects();
            let (status, rate, current, duration) = (
                o.player.time_control_status(),
                o.player.rate(),
                asset::seconds(o.player.current_time()),
                asset::seconds(o.item.duration()),
            );
            (
                status == AVPlayerTimeControlStatus::WaitingToPlayAtSpecifiedRate,
                status == AVPlayerTimeControlStatus::Paused,
                rate,
                o.ended.load(Ordering::Acquire),
                current,
                duration,
            )
        };
        let is_video = self.shared.kind == Kind::Video;
        let remote_video = is_video && !self.player().is_local;
        // talia: see `stands_at`.
        let current = if remote_video {
            let p = self.player();
            playback::stands_at(current, p.playback_floor.map(PlaybackFloor::target), p.shown_since_seek)
        } else {
            current
        };
        let pip_active = self.native.pip.suppresses_stall_recovery();
        match playback::classify_playback(waiting, paused, rate, ended, current, duration) {
            PlaybackCheck::Running => {
                // talia: back to the last picture, and on from there when a second is loaded.
                if remote_video && !waiting && !pip_active && let Some(shown) = self.player().shown_since_seek {
                    let (until, all) = asset::loaded(&self.objects().item, current);
                    if playback::runs_blind(until, current, shown) {
                        self.seek_to(shown, true);
                        self.player().dry = Some((now, all));
                        return false;
                    }
                }
                if ended && !waiting && !paused && rate > 0.0 {
                    self.objects().ended.store(false, Ordering::Release);
                }
                let ended_now = ended && (waiting || paused || rate == 0.0);
                let (action, want, clear_recreates, resume_at) = {
                    let p = self.player();
                    p.dry = None;
                    let action = p.stalls.observe(StallSample {
                        is_local_video: is_video && p.is_local,
                        desired_rate: p.desired_rate,
                        current,
                        raw_item_time: p.last_raw_item_time,
                        duration,
                        did_play_to_end: ended_now,
                        pip_active,
                        now,
                    });
                    if action == StallAction::Nudge {
                        p.last_resume = Some(now);
                    }
                    let resume_at = (action == StallAction::Recreate).then(|| {
                        playback::recreate_resume_time(0.0, current, p.playback_floor.map(PlaybackFloor::target), p.shown_since_seek)
                    });
                    (action, p.desired_rate, p.stalls.recreates() == 0, resume_at)
                };
                if clear_recreates {
                    self.native.pending_recreates = 0;
                }
                match action {
                    StallAction::None => {}
                    StallAction::Nudge if want > 0.0 => {
                        start_native_playback(&self.objects().player, want, true);
                    }
                    StallAction::Nudge => {}
                    StallAction::Recreate => {
                        self.recreate = true;
                        self.resume_at = resume_at;
                    }
                }
                false
            }
            PlaybackCheck::Ended => true,
            PlaybackCheck::Resume => {
                if ended {
                    self.objects().ended.store(false, Ordering::Release);
                }
                // talia: a video from an address that ran empty goes on when `goes_on` says so. When nothing
                // comes any more, a seek to where it stands asks for it again.
                let mut goes_on = true;
                if remote_video {
                    let (until, all) = asset::loaded(&self.objects().item, current);
                    let p = self.player();
                    goes_on = playback::goes_on(until, current, duration, p.desired_rate);
                    let (since, had) = playback::still_dry(p.dry, all, now);
                    p.dry = Some((since, had));
                    let waited = now.saturating_duration_since(since) >= playback::DRY_PATIENCE;
                    if waited && !goes_on && !pip_active && p.desired_rate > 0.0 {
                        self.seek_to(current, true);
                        self.player().dry = Some((now, had));
                        return false;
                    }
                }
                let (action, retry, resume_at) = {
                    let p = self.player();
                    let action = p.stalls.observe(StallSample {
                        is_local_video: is_video && p.is_local,
                        desired_rate: p.desired_rate,
                        current,
                        raw_item_time: p.last_raw_item_time,
                        duration,
                        did_play_to_end: false,
                        pip_active,
                        now,
                    });
                    let retry = if !pip_active
                        && action != StallAction::Recreate
                        && p.desired_rate > 0.0
                        && playback::resume_due(p.last_resume, now)
                        && goes_on
                    {
                        p.dry = None;
                        p.last_resume = Some(now);
                        Some((p.desired_rate, p.is_local))
                    } else {
                        None
                    };
                    let resume_at = (action == StallAction::Recreate).then(|| {
                        playback::recreate_resume_time(0.0, current, p.playback_floor.map(PlaybackFloor::target), p.shown_since_seek)
                    });
                    (action, retry, resume_at)
                };
                if action == StallAction::Recreate {
                    self.recreate = true;
                    self.resume_at = resume_at;
                } else if let Some((want, is_local)) = retry {
                    start_native_playback(&self.objects().player, want, is_local);
                }
                false
            }
        }
    }
}
