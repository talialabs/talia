//! The texts being read (`synthesisStreams.ts`): each has a token that opens
//! its audio and asks for its words. It is dropped when nobody comes for it.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::stream::{self, Stream};
use hyper::body::Bytes;
use serde::Serialize;
use talia_prims::{Clock, clock};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::cloud::synthesize::{Level, Part, Pcm, Reason, levels, thousandths};
use crate::mp3;
use crate::words::Word;

/// A started stream nobody opens is abandoned.
const UNREAD: Duration = Duration::from_secs(30);
/// Players reconnect, such as Safari probing a range before the real request.
const RECONNECT: Duration = Duration::from_secs(5);
/// Finished audio stays for players that ask again after playing.
const FINISHED: Duration = Duration::from_secs(120);
/// A read of the timings answers by then even when nothing changed.
const TIMINGS_WAIT: Duration = Duration::from_secs(10);

/// Speech that starts at a word is made from its sentence's start, for the
/// voice's sake. Its audio is held until that word is timed, then given from
/// the frame it starts in.
struct Lead {
    from: usize,
    held: Vec<u8>,
    words: Vec<Word>,
    levels: Vec<Level>,
    /// The seconds left out, once the audio is let go.
    cut: Option<f64>,
}

#[derive(Default)]
struct State {
    audio: Vec<Bytes>,
    words: Vec<Word>,
    levels: Vec<Level>,
    duration: mp3::Duration,
    lead: Option<Lead>,
    /// All the audio is here.
    done: bool,
    /// Every word is timed; this can trail `done` while the last audio is
    /// aligned.
    timed: bool,
    failed: Option<Reason>,
    readers: usize,
    ever_read: bool,
    /// A later reader or idle period supersedes an earlier expiry.
    idle: u64,
}

impl State {
    fn chunk(&mut self, chunk: Bytes) {
        self.duration.push(&chunk);
        self.audio.push(chunk);
    }

    /// Words as they are after the cut: the ones before `from` are dropped and
    /// the rest moved to the released audio's clock.
    fn shifted(words: Vec<Word>, from: usize, cut: f64) -> impl Iterator<Item = Word> {
        words
            .into_iter()
            .filter(move |word| word.end > from)
            .map(move |mut word| {
                word.start_seconds = thousandths((word.start_seconds - cut).max(0.0));
                word.end_seconds = thousandths((word.end_seconds - cut).max(0.0));
                word
            })
    }

    /// Lets the held audio go from the frame the word at `from` starts in. With
    /// `force` no more timings can come, so it goes from the start if need be.
    fn release(&mut self, force: bool) {
        let Some(lead) = &mut self.lead else { return };
        if lead.cut.is_some() {
            return;
        }
        let target = lead.words.iter().find(|word| word.end > lead.from);
        let target = target.map(|word| word.start_seconds);
        if target.is_none() && !force {
            return;
        }
        let frame = target.and_then(|seconds| mp3::frame_from(&lead.held, seconds));
        let Some((offset, cut)) = frame.or_else(|| force.then_some((0, 0.0))) else {
            return;
        };
        lead.cut = Some(cut);
        let from = lead.from;
        let words = std::mem::take(&mut lead.words);
        let levels = std::mem::take(&mut lead.levels);
        let audio = Bytes::from(std::mem::take(&mut lead.held).split_off(offset));
        if !audio.is_empty() {
            self.chunk(audio);
        }
        self.words.extend(Self::shifted(words, from, cut));
        self.add_levels(levels);
    }

    fn add_levels(&mut self, levels: Vec<Level>) {
        match &mut self.lead {
            Some(Lead {
                cut: None,
                levels: held,
                ..
            }) => held.extend(levels),
            lead => {
                let cut = lead.as_ref().and_then(|lead| lead.cut).unwrap_or(0.0);
                let kept = levels.into_iter().filter(|level| level.seconds >= cut);
                self.levels.extend(kept.map(|level| Level {
                    seconds: thousandths(level.seconds - cut),
                    ..level
                }));
            }
        }
    }

    fn apply(&mut self, part: Part) {
        match part {
            Part::Audio(chunk) => match &mut self.lead {
                Some(lead) if lead.cut.is_none() => {
                    lead.held.extend_from_slice(&chunk);
                    self.release(false);
                }
                _ => self.chunk(chunk),
            },
            Part::Words(words) => match &mut self.lead {
                None => self.words.extend(words),
                Some(lead) => match lead.cut {
                    Some(cut) => {
                        let from = lead.from;
                        self.words.extend(Self::shifted(words, from, cut));
                    }
                    None => {
                        lead.words.extend(words);
                        self.release(false);
                    }
                },
            },
            // Loudness is measured on the PCM, which is what the MP3 holds
            // after its encoder's delay.
            Part::Pcm(pcm) => {
                let start = pcm.start_seconds + mp3::ENCODER_DELAY / f64::from(pcm.rate);
                self.add_levels(levels(&pcm.samples, pcm.rate, start));
            }
        }
    }

    /// No more timings will come, so what waits for one is let go. What a
    /// failed reading held back is not to be heard.
    fn untimed(&mut self) {
        if self.failed.is_none() {
            self.release(true);
        }
    }

    fn finish(&mut self) {
        self.untimed();
        self.done = true;
    }
}

struct Job {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
    /// The task that reads the text.
    task: Mutex<Option<AbortHandle>>,
}

impl Job {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state());
        self.changed.send_modify(|count| *count += 1);
    }

    fn stop(&self) {
        let task = self.task.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(task) = task.as_ref() {
            task.abort();
        }
    }

    /// Waits until `ready` says so.
    async fn until(&self, mut ready: impl FnMut(&State) -> bool) {
        let mut changes = self.changed.subscribe();
        while !ready(&self.state()) {
            if changes.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Says that a reading ended, however its task did.
struct Ending(Arc<Job>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.update(|state| {
            // It did not get to its end.
            if !state.done {
                state.failed.get_or_insert("unavailable");
                state.finish();
            }
            state.timed = true;
        });
    }
}

/// What times the words of a reading: it takes the reading's PCM and gives
/// back words.
pub(crate) struct Timed {
    job: Arc<Job>,
    pcm: mpsc::UnboundedReceiver<Pcm>,
}

impl Timed {
    /// The next part of the audio; nothing once all of it has come.
    pub(crate) async fn next(&mut self) -> Option<Pcm> {
        self.pcm.recv().await
    }

    pub(crate) fn words(&self, words: Vec<Word>) {
        if !words.is_empty() {
            self.job.update(|state| state.apply(Part::Words(words)));
        }
    }

    /// No word of this reading will be timed from here on.
    pub(crate) fn untimed(&self) {
        self.job.update(State::untimed);
    }

    pub(crate) fn failed(&self) -> bool {
        self.job.state().failed.is_some()
    }
}

/// `SpeechSynthesisTimings`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Timings {
    words: Vec<Word>,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<Vec<Level>>,
    done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<f64>,
}

type Jobs = Arc<Mutex<HashMap<String, Arc<Job>>>>;

#[derive(Default)]
pub(crate) struct Streams {
    jobs: Jobs,
}

fn lock(jobs: &Jobs) -> MutexGuard<'_, HashMap<String, Arc<Job>>> {
    jobs.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Drops the stream of `token` once it has had no reader for a while.
fn expire_when_idle(jobs: Jobs, job: Arc<Job>, token: String, time: Arc<dyn Clock>) {
    let (generation, grace) = {
        let mut state = job.state();
        state.idle += 1;
        let grace = if state.done {
            FINISHED
        } else if state.ever_read {
            RECONNECT
        } else {
            UNREAD
        };
        (state.idle, grace)
    };
    let sleep = time.sleep(grace);
    tokio::spawn(async move {
        sleep.await;
        let state = job.state();
        if state.idle != generation || state.readers > 0 {
            return;
        }
        drop(state);
        lock(&jobs).remove(&token);
        job.stop();
    });
}

/// Held while a reader takes the audio.
struct Reader {
    jobs: Jobs,
    job: Arc<Job>,
    token: String,
    time: Arc<dyn Clock>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        let last = {
            let mut state = self.job.state();
            state.readers -= 1;
            state.readers == 0
        };
        if last && tokio::runtime::Handle::try_current().is_ok() {
            expire_when_idle(
                Arc::clone(&self.jobs),
                Arc::clone(&self.job),
                self.token.clone(),
                Arc::clone(&self.time),
            );
        }
    }
}

/// What a reader has had so far.
struct Reading {
    reader: Reader,
    head: Option<Bytes>,
    sent: usize,
    changes: watch::Receiver<u64>,
    ended: bool,
}

impl Streams {
    /// Starts reading with `source` and answers with the stream's token once
    /// there is audio, so a provider's refusal is the answer to the request.
    /// `timing` times words of audio that comes without them, off the audio's
    /// own path.
    pub(crate) async fn start<Source, Timing>(
        &self,
        token: String,
        time: Arc<dyn Clock>,
        from: Option<usize>,
        source: impl FnOnce(mpsc::Sender<Part>) -> Source,
        timing: impl FnOnce(Timed) -> Timing,
    ) -> Result<String, Reason>
    where
        Source: Future<Output = Result<(), Reason>> + Send + 'static,
        Timing: Future<Output = ()> + Send + 'static,
    {
        let lead = from.map(|from| Lead {
            from,
            held: Vec::new(),
            words: Vec::new(),
            levels: Vec::new(),
            cut: None,
        });
        let job = Arc::new(Job {
            state: Mutex::new(State {
                lead,
                ..State::default()
            }),
            changed: watch::Sender::new(0),
            task: Mutex::new(None),
        });
        let (out, mut parts) = mpsc::channel(8);
        let source = source(out);
        let (pcm, heard) = mpsc::unbounded_channel();
        let timing = timing(Timed {
            job: Arc::clone(&job),
            pcm: heard,
        });
        let shared = Arc::clone(&job);
        let (timed, all_timed) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            // Should the source panic, the reading still ends, as a failure.
            let _ending = Ending(Arc::clone(&shared));
            let synthesis = async {
                let keep = async {
                    while let Some(part) = parts.recv().await {
                        let copy = match &part {
                            Part::Pcm(heard) => Some(heard.copy()),
                            _ => None,
                        };
                        shared.update(|state| state.apply(part));
                        if let Some(copy) = copy {
                            // Nothing takes it once the timing has ended.
                            let _ = pcm.send(copy);
                        }
                    }
                };
                let (read, ()) = tokio::join!(source, keep);
                let mut leads = false;
                shared.update(|state| {
                    state.failed = read.err();
                    leads = state.lead.is_some();
                });
                // The last the timing hears of the audio.
                drop(pcm);
                // Held audio is let go by the timing once it has timed the last
                // of it.
                if leads {
                    let _ = all_timed.await;
                }
                shared.update(State::finish);
            };
            let timing = async {
                timing.await;
                let _ = timed.send(());
                shared.update(|state| state.timed = true);
            };
            tokio::join!(synthesis, timing);
        });
        *job.task.lock().unwrap_or_else(PoisonError::into_inner) = Some(task.abort_handle());

        // A request that is given up stops its reading.
        struct Starting(Option<Arc<Job>>);
        impl Drop for Starting {
            fn drop(&mut self) {
                if let Some(job) = &self.0 {
                    job.stop();
                }
            }
        }
        let mut starting = Starting(Some(Arc::clone(&job)));
        job.until(|state| !state.audio.is_empty() || state.done)
            .await;
        {
            let state = job.state();
            if let Some(reason) = state.failed {
                return Err(reason);
            }
            if state.audio.is_empty() {
                return Err("unavailable");
            }
        }
        starting.0 = None;
        lock(&self.jobs).insert(token.clone(), Arc::clone(&job));
        expire_when_idle(Arc::clone(&self.jobs), job, token.clone(), time);
        Ok(token)
    }

    /// The audio from its start, or from the frame playing at `at` seconds,
    /// then as it comes. Nothing once expired or before that audio exists.
    pub(crate) fn read(
        &self,
        token: &str,
        at: Option<f64>,
        time: Arc<dyn Clock>,
    ) -> Option<impl Stream<Item = io::Result<Bytes>> + Send + 'static + use<>> {
        let job = Arc::clone(lock(&self.jobs).get(token)?);
        let (head, sent) = {
            let mut state = job.state();
            let cut = match at {
                None => (None, 0),
                Some(at) => {
                    let audio = state.audio.concat();
                    let (offset, _) = mp3::frame_from(&audio, at)?;
                    let head = Bytes::from(audio).slice(offset..);
                    (Some(head), state.audio.len())
                }
            };
            state.readers += 1;
            state.ever_read = true;
            state.idle += 1;
            cut
        };
        let reading = Reading {
            changes: job.changed.subscribe(),
            reader: Reader {
                jobs: Arc::clone(&self.jobs),
                job,
                token: token.to_owned(),
                time,
            },
            head,
            sent,
            ended: false,
        };
        Some(stream::unfold(reading, |mut reading| async move {
            if let Some(head) = reading.head.take() {
                return Some((Ok(head), reading));
            }
            loop {
                if reading.ended {
                    return None;
                }
                let (chunk, done, failed) = {
                    let state = reading.reader.job.state();
                    let chunk = state.audio.get(reading.sent).cloned();
                    (chunk, state.done, state.failed.is_some())
                };
                if let Some(chunk) = chunk {
                    reading.sent += 1;
                    return Some((Ok(chunk), reading));
                }
                if done {
                    reading.ended = true;
                    // A cut-off stream fails its player rather than ending as
                    // if it were whole.
                    return failed
                        .then(|| (Err(io::Error::other("speech synthesis failed")), reading));
                }
                if reading.changes.changed().await.is_err() {
                    return None;
                }
            }
        }))
    }

    /// The words after the first `after`, once there are any or the reading
    /// ends; with `levels_after`, the loudness after that many too.
    pub(crate) async fn timings(
        &self,
        token: &str,
        after: usize,
        levels_after: Option<usize>,
        time: &dyn Clock,
    ) -> Timings {
        let Some(job) = lock(&self.jobs).get(token).map(Arc::clone) else {
            return Timings {
                words: Vec::new(),
                levels: None,
                done: true,
                duration_seconds: None,
            };
        };
        let news = job.until(|state| {
            state.timed
                || state.words.len() > after
                || levels_after.is_some_and(|after| state.levels.len() > after)
        });
        clock::timeout(time, TIMINGS_WAIT, news).await;
        let state = job.state();
        Timings {
            words: state.words.get(after..).unwrap_or_default().to_vec(),
            levels: levels_after
                .map(|after| state.levels.get(after..).unwrap_or_default().to_vec()),
            done: state.timed,
            duration_seconds: (state.timed && state.failed.is_none())
                .then_some(state.duration.seconds),
        }
    }
}
