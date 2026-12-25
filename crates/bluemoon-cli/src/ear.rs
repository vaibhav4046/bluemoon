//! The second ear. A voice is the only way on the screen to end work, so
//! "stop" must be heard also while the usual listener is held: by a saved
//! routine, by a speech engine that hangs, or by a live voice session.

use crate::flow::OutputWatch;
use crate::phrases::{after_wake, is_stop_order};
use bluemoon_voice::{mic::MicCapture, EnergyVad, SttProvider, VadEvent};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A sentence with more sound than this is no "stop".
pub(crate) const AT_MOST_S: f64 = 3.0;
/// The usual listener gets this long to hear a sentence before the ear does.
const PATIENCE: Duration = Duration::from_millis(400);
/// An engine that says nothing for this long is taken for hung.
const ENGINE_TIME: Duration = Duration::from_millis(1500);

/// What the usual listener and the ear know about each other. Sentences have
/// numbers, in the order in which they were said.
#[derive(Default)]
pub(crate) struct Sign {
    /// Counts the "stop"s that the ear heard.
    count: AtomicU64,
    /// Sentences before this number were said before a stop.
    dropped: AtomicU64,
    /// The usual listener heard the sentences before this number.
    heard: AtomicU64,
    /// Said "stop listening".
    asleep: AtomicBool,
    /// Routines and model calls that the worker does now.
    busy: AtomicU64,
}

/// The worker does something that a stop can end, until this is dropped.
pub(crate) struct Work<'a>(&'a Sign);

impl Drop for Work<'_> {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Sign {
    /// The worker says if Blue Moon listens at all: "stop listening".
    pub(crate) fn set_awake(&self, awake: bool) {
        self.asleep.store(!awake, Ordering::SeqCst);
    }

    pub(crate) fn is_awake(&self) -> bool {
        !self.asleep.load(Ordering::SeqCst)
    }

    pub(crate) fn work(&self) -> Work<'_> {
        self.busy.fetch_add(1, Ordering::SeqCst);
        Work(self)
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst) > 0
    }

    /// The stops until now. Keep it to see a later one.
    pub(crate) fn now(&self) -> u64 {
        self.count.load(Ordering::SeqCst)
    }

    pub(crate) fn stopped_since(&self, then: u64) -> bool {
        self.now() != then
    }

    /// Ready when a stop came after `then`.
    pub(crate) async fn stop_after(&self, then: u64) {
        while !self.stopped_since(then) {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    /// Sentence `id` was a "stop": it and all before it are done with.
    pub(crate) fn stop(&self, id: u64) {
        self.dropped.fetch_max(id + 1, Ordering::SeqCst);
        self.count.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn is_dropped(&self, id: u64) -> bool {
        id < self.dropped.load(Ordering::SeqCst)
    }

    pub(crate) fn mark_heard(&self, id: u64) {
        self.heard.fetch_max(id + 1, Ordering::SeqCst);
    }

    fn has_heard(&self, id: u64) -> bool {
        id < self.heard.load(Ordering::SeqCst)
    }
}

/// An engine for when the main one hangs: the one that Windows has.
pub(crate) fn backup(
    main: &dyn SttProvider,
    cfg: &bluemoon_core::config::BlueMoonConfig,
) -> Option<Box<dyn SttProvider>> {
    (main.name() != "windows:sapi")
        .then(|| bluemoon_voice::resolve_stt("native", cfg).ok())
        .flatten()
}

/// Does this sound say "stop"? A main engine that fails or hangs passes it on
/// to the backup. Over the sound of the PC a video can say "stop", so there only
/// "Blue Moon, stop" counts.
async fn says_stop(
    main: &dyn SttProvider,
    backup: Option<&dyn SttProvider>,
    samples: &[i16],
    rate: u32,
    over_audio: bool,
) -> bool {
    for engine in std::iter::once(main).chain(backup) {
        let asked = tokio::time::timeout(ENGINE_TIME, engine.transcribe(samples, rate)).await;
        if let Ok(Ok(words)) = asked {
            return is_stop_order(&words) && (!over_audio || after_wake(&words).is_some());
        }
    }
    false
}

/// A runtime that does not wait at its end for an engine that hangs.
fn with_runtime(work: impl FnOnce(&tokio::runtime::Runtime)) {
    match tokio::runtime::Runtime::new() {
        Ok(runtime) => {
            work(&runtime);
            runtime.shutdown_background();
        }
        Err(e) => eprintln!("runtime: {e}"),
    }
}

/// A short sentence: its number, its sound, when it was said, and if the PC played
/// sound over it.
pub(crate) type Short = (u64, Vec<i16>, Instant, bool);

/// The ear of the voice loop. Send it each short sentence; it acts on a "stop"
/// that the usual listener did not take in time. It drops words only while
/// something runs: else a dictated "cancel" would be lost.
pub(crate) fn start(
    main: Arc<dyn SttProvider>,
    backup: Option<Box<dyn SttProvider>>,
    rate: u32,
    sign: Arc<Sign>,
    is_working: impl Fn() -> bool + Send + 'static,
    on_stop: impl Fn() + Send + 'static,
) -> Sender<Short> {
    let (tx, rx) = mpsc::channel::<Short>();
    std::thread::spawn(move || {
        with_runtime(|runtime| {
            for (id, samples, said, over_audio) in rx {
                std::thread::sleep(PATIENCE.saturating_sub(said.elapsed()));
                if sign.has_heard(id) || !sign.is_awake() {
                    continue;
                }
                let backup = backup.as_deref();
                let is_stop =
                    runtime.block_on(says_stop(main.as_ref(), backup, &samples, rate, over_audio));
                if is_stop && !sign.has_heard(id) && is_working() {
                    sign.stop(id);
                    on_stop();
                }
            }
        });
    });
    tx
}

/// Listen to the microphone until `done`. True when a "stop" was said. Over the
/// sound of the PC it needs the name: a video can say "stop".
fn watch(
    mic: &MicCapture,
    main: &dyn SttProvider,
    backup: Option<&dyn SttProvider>,
    playing: &mut dyn FnMut() -> bool,
    done: &dyn Fn() -> bool,
) -> bool {
    let rate = mic.rate();
    let mut vad = EnergyVad::new(rate);
    // Room for the silence before and after the word.
    let longest = ((AT_MOST_S + 1.0) * f64::from(rate)) as usize;
    let mut found = false;
    // Chunks of this sentence with sound on the output, and without.
    let (mut over, mut quiet) = (0_u32, 0_u32);
    with_runtime(|runtime| {
        const WAIT: Duration = Duration::from_millis(50);
        while !found && !done() {
            let asked = Instant::now();
            let Some(chunk) = mic.next_chunk(WAIT) else {
                // No sound and no wait: the microphone is gone.
                if asked.elapsed() < WAIT / 5 {
                    break;
                }
                continue;
            };
            if playing() {
                over += 1;
            } else {
                quiet += 1;
            }
            if let VadEvent::End(sentence) = vad.push(&chunk) {
                // The same rule as the usual listener: a third of the time.
                let over_audio = over * 2 > quiet;
                found = !sentence.is_empty()
                    && sentence.len() <= longest
                    && runtime.block_on(says_stop(main, backup, &sentence, rate, over_audio));
                (over, quiet) = (0, 0);
            } else if vad.is_idle() {
                (over, quiet) = (0, 0);
            }
        }
    });
    found
}

/// Run `work` while the ear listens on the same microphone, which the usual
/// loop does not read in that time. A "stop" sets `stop`. With `guard`, the
/// sound of the PC is no voice.
pub(crate) fn while_listening<T>(
    mic: Option<&mut MicCapture>,
    main: &dyn SttProvider,
    backup: Option<&dyn SttProvider>,
    guard: bool,
    stop: &AtomicBool,
    work: impl FnOnce() -> T,
) -> T {
    let Some(mic) = mic else {
        return work();
    };
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let is_over = || done.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst);
            let mut pc = guard.then(OutputWatch::start);
            let mut playing = || pc.as_mut().is_some_and(OutputWatch::playing);
            if watch(mic, main, backup, &mut playing, &is_over) {
                stop.store(true, Ordering::SeqCst);
            }
        });
        let result = work();
        done.store(true, Ordering::SeqCst);
        result
    })
}

/// An ear with its own microphone, for a live session with a hosted model: its
/// words come back only between two tool calls. It ends when this is dropped.
pub struct OwnEar(Arc<AtomicBool>);

impl OwnEar {
    pub fn start(cfg: bluemoon_core::config::BlueMoonConfig, stop: Arc<AtomicBool>) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let ended = done.clone();
        std::thread::spawn(move || {
            let Ok(main) = crate::flow::speech(&cfg) else {
                return;
            };
            let Ok(mic) = MicCapture::start_named(&cfg.voice.microphone) else {
                return;
            };
            let spare = backup(main.as_ref(), &cfg);
            let is_over = || ended.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst);
            // The model speaks through the same PC, and can say "stop" itself.
            let mut pc = cfg.voice.guard_played_audio.then(OutputWatch::start);
            let mut playing = || pc.as_mut().is_some_and(OutputWatch::playing);
            if watch(
                &mic,
                main.as_ref(),
                spare.as_deref(),
                &mut playing,
                &is_over,
            ) {
                stop.store(true, Ordering::SeqCst);
            }
        });
        Self(done)
    }
}

impl Drop for OwnEar {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An engine that says these words, or never says anything.
    struct Engine(Option<&'static str>);

    impl SttProvider for Engine {
        fn name(&self) -> &str {
            "test"
        }
        fn transcribe<'a>(&'a self, _: &'a [i16], _: u32) -> bluemoon_voice::stt::SttFuture<'a> {
            Box::pin(async move {
                match self.0 {
                    Some(words) => Ok(words.to_string()),
                    None => std::future::pending().await,
                }
            })
        }
    }

    /// Send sentence 0 to the ear and give it time. True when it stopped.
    fn ear_stops(main: Option<&'static str>, backup: &'static str, sign: Arc<Sign>) -> bool {
        ear_stops_at_work(main, backup, sign, true)
    }

    fn ear_stops_at_work(
        main: Option<&'static str>,
        backup: &'static str,
        sign: Arc<Sign>,
        is_working: bool,
    ) -> bool {
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let spare: Box<dyn SttProvider> = Box::new(Engine(Some(backup)));
        let ear = start(
            Arc::new(Engine(main)),
            Some(spare),
            16_000,
            sign,
            move || is_working,
            move || flag.store(true, Ordering::SeqCst),
        );
        ear.send((0, vec![0; 160], Instant::now(), false)).unwrap();
        let began = Instant::now();
        while !stopped.load(Ordering::SeqCst) && began.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(20));
        }
        stopped.load(Ordering::SeqCst)
    }

    #[test]
    fn stop_is_heard_when_the_listener_is_held_or_the_engine_hangs() {
        let sign = Arc::new(Sign::default());
        assert!(ear_stops(Some("Stop."), "", sign.clone()));
        assert!(sign.stopped_since(0) && sign.is_dropped(0) && !sign.is_dropped(1));
        // The main engine hangs: the backup hears it.
        assert!(ear_stops(None, "stop", Arc::default()));
    }

    #[test]
    fn the_ear_leaves_other_words_and_heard_sentences_alone() {
        assert!(!ear_stops(Some("open notepad"), "stop", Arc::default()));
        let sign = Arc::new(Sign::default());
        sign.mark_heard(0);
        assert!(!ear_stops(Some("stop"), "", sign));
    }

    #[test]
    fn a_dictated_cancel_stays_when_nothing_runs() {
        let sign = Arc::new(Sign::default());
        assert!(!ear_stops_at_work(Some("cancel"), "", sign.clone(), false));
        assert!(!sign.is_dropped(0), "the sentence was thrown away");
    }

    #[test]
    fn the_ear_hears_nothing_after_stop_listening() {
        let sign = Arc::new(Sign::default());
        sign.set_awake(false);
        assert!(!ear_stops(Some("stop"), "", sign));
    }

    /// Half a second of a loud tone between silence.
    fn a_word(rate: u32) -> Vec<i16> {
        let tone = (0..rate / 2).map(|n| if n / 20 % 2 == 0 { 9000 } else { -9000 });
        let quiet = |seconds: u32| std::iter::repeat_n(0_i16, (rate * seconds) as usize);
        quiet(1).chain(tone).chain(quiet(2)).collect()
    }

    #[test]
    fn a_stop_that_the_pc_plays_is_no_stop() {
        let mic = MicCapture::from_recording(a_word(16_000), 16_000);
        let began = Instant::now();
        let is_over = || began.elapsed() > Duration::from_secs(5);
        let engine = Engine(Some("stop"));
        assert!(!watch(&mic, &engine, None, &mut || true, &is_over));
    }

    #[test]
    fn the_name_and_stop_end_work_while_the_pc_plays_sound() {
        let mic = MicCapture::from_recording(a_word(16_000), 16_000);
        let began = Instant::now();
        let is_over = || began.elapsed() > Duration::from_secs(5);
        let engine = Engine(Some("Blue Moon, stop."));
        assert!(watch(&mic, &engine, None, &mut || true, &is_over));
    }

    #[test]
    fn a_microphone_that_went_away_ends_the_watch() {
        // An empty recording ends at once, as a pulled out microphone does.
        let mic = MicCapture::from_recording(Vec::new(), 16_000);
        let looks = std::cell::Cell::new(0_u32);
        let is_over = || {
            looks.set(looks.get() + 1);
            looks.get() > 10_000
        };
        let engine = Engine(None);
        assert!(!watch(&mic, &engine, None, &mut || false, &is_over));
        assert!(looks.get() < 100, "the loop span {} times", looks.get());
    }

    #[test]
    fn stop_is_heard_while_other_work_holds_the_microphone_loop() {
        // Silence, half a second of a loud tone, then silence.
        let rate = 16_000_u32;
        let tone = (0..rate / 2).map(|n| if n / 20 % 2 == 0 { 9000 } else { -9000 });
        let quiet = |seconds: u32| std::iter::repeat_n(0_i16, (rate * seconds) as usize);
        let sound: Vec<i16> = quiet(1).chain(tone).chain(quiet(2)).collect();
        let mut mic = MicCapture::from_recording(sound, rate);
        let stop = AtomicBool::new(false);
        let began = Instant::now();
        let engine = Engine(Some("stop"));
        while_listening(Some(&mut mic), &engine, None, false, &stop, || {
            while !stop.load(Ordering::SeqCst) && began.elapsed() < Duration::from_secs(8) {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        assert!(stop.load(Ordering::SeqCst), "the stop was not heard");
        assert!(began.elapsed() < Duration::from_secs(5));
    }
}
