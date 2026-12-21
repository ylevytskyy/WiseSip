//! Live media in and out of a call: feeds that a person's microphone and camera push into, and
//! taps that the far side's audio and video come out of. A feed is shared between the thread
//! that fills it and the task or thread that sends from it; a tap is a shared callable that is
//! called on the audio task and on the video thread.

use crate::state::CallId;
use std::{
    cell::Cell,
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, Weak},
    time::Instant,
};
use wisesip_audio::stream::FRAME_SAMPLES;
use wisesip_video::Frame;

/// The most audio a feed keeps: 200 ms at 8 kHz. Older samples are dropped to stay within it.
pub const AUDIO_FEED_CAPACITY: usize = 1_600;

/// The only picture size a call carries.
const PICTURE_WIDTH: u32 = 640;
const PICTURE_HEIGHT: u32 = 480;

/// What receives each 20 ms frame of the audio from the far end.
pub type AudioTap = Arc<dyn Fn(&[i16; FRAME_SAMPLES]) + Send + Sync>;

/// What receives each picture decoded from the far end's video.
pub type VideoTap = Arc<dyn Fn(&Frame) + Send + Sync>;

/// What a tap is given now, besides the frame itself.
#[derive(Clone, Copy)]
struct Tapped {
    call: Option<CallId>,
    received: Option<Instant>,
}

thread_local! {
    static TAPPED: Cell<Tapped> = const {
        Cell::new(Tapped { call: None, received: None })
    };
}

fn while_tapped<T>(tapped: Tapped, tap: impl FnOnce() -> T) -> T {
    let before = TAPPED.replace(tapped);
    let result = tap();
    TAPPED.set(before);
    result
}

/// The call that what a tap is given now is of; `None` outside a tap, and in a call without an
/// id.
#[doc(hidden)]
pub fn tapped_call() -> Option<CallId> {
    TAPPED.get().call
}

/// Run `tap` for something of `call`.
#[doc(hidden)]
pub fn tap_of_call<T>(call: CallId, tap: impl FnOnce() -> T) -> T {
    let call = Some(call);
    while_tapped(
        Tapped {
            call,
            ..TAPPED.get()
        },
        tap,
    )
}

/// When the frame that a tap is given now was received; it has waited for its turn since. Now,
/// when nobody knows.
pub(crate) fn tapped_at() -> Instant {
    TAPPED.get().received.unwrap_or_else(Instant::now)
}

/// Run `tap` for a frame that was received at `received`.
pub(crate) fn tap_received<T>(received: Option<Instant>, tap: impl FnOnce() -> T) -> T {
    while_tapped(
        Tapped {
            received,
            ..TAPPED.get()
        },
        tap,
    )
}

/// A bounded queue of 8 kHz mono samples that a call sends from. Clones share the queue.
#[derive(Debug, Clone, Default)]
pub struct AudioFeed {
    state: Arc<Mutex<AudioState>>,
}

#[derive(Debug, Default)]
struct AudioState {
    queue: VecDeque<i16>,
    /// How many samples of the queue, from the oldest on, were captured at which time.
    runs: VecDeque<(usize, Instant)>,
    muted: bool,
    /// When the far end of the call that sends from the feed last came to hear it: the media
    /// started or went on, or the feed was unmuted. Nothing older is sent.
    began: Option<Instant>,
}

impl AudioState {
    fn extend(&mut self, samples: &[i16], runs: impl IntoIterator<Item = (usize, Instant)>) {
        self.queue.extend(samples);
        self.runs
            .extend(runs.into_iter().filter(|(len, _)| *len > 0));
    }

    /// Take the oldest `count` samples out of the runs, which are told.
    fn take_runs(&mut self, mut count: usize, mut taken: impl FnMut(usize, Instant)) {
        while count > 0
            && let Some((len, at)) = self.runs.front_mut()
        {
            let part = count.min(*len);
            taken(part, *at);
            *len -= part;
            count -= part;
            if *len == 0 {
                self.runs.pop_front();
            }
        }
    }

    fn keep_newest(&mut self, max_samples: usize) {
        let excess = self.queue.len().saturating_sub(max_samples);
        self.queue.drain(..excess);
        self.take_runs(excess, |_, _| {});
    }

    fn clear(&mut self) {
        self.queue.clear();
        self.runs.clear();
    }

    fn begin(&mut self) {
        self.clear();
        self.began = Some(Instant::now());
    }
}

/// 20 ms of captured sound that several far ends may hear, each from a time of its own on.
pub(crate) struct Captured {
    samples: [i16; FRAME_SAMPLES],
    /// How many samples were captured at which time, in order.
    runs: Vec<(usize, Instant)>,
}

impl Captured {
    /// The frame with silence in place of what was captured before `since`.
    pub(crate) fn since(&self, since: Option<Instant>) -> [i16; FRAME_SAMPLES] {
        let mut frame = self.samples;
        let mut start = 0;
        for (len, at) in &self.runs {
            if is_old(*at, since) {
                frame[start..start + len].fill(0);
            }
            start += len;
        }
        frame
    }
}

/// Whether what was captured at `at` is older than what may be sent from `began` on.
fn is_old(at: Instant, began: Option<Instant>) -> bool {
    began.is_some_and(|began| at < began)
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic in another holder leaves plain data behind; keep going with it.
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl AudioFeed {
    pub fn new() -> AudioFeed {
        AudioFeed::default()
    }

    /// Queue `samples` to be sent. At most [`AUDIO_FEED_CAPACITY`] samples (200 ms) are kept:
    /// when more are queued, the oldest are dropped.
    pub fn push(&self, samples: &[i16]) {
        self.push_captured(samples, Instant::now());
    }

    /// Like [`push`](Self::push), of samples that the feed's owner was given at `at` and has
    /// converted since: they are dropped when the far end has come to hear the feed meanwhile.
    pub fn push_captured(&self, samples: &[i16], at: Instant) {
        self.push_keep_newest(samples, AUDIO_FEED_CAPACITY, at);
    }

    /// Like [`push_captured`](Self::push_captured), of samples that were converted with a filter
    /// and so may have something older in them: `runs` says how many of them, in order, have
    /// nothing in them from before which time.
    #[doc(hidden)]
    pub fn push_filtered(&self, samples: &[i16], at: Instant, runs: &[(usize, Instant)]) {
        debug_assert_eq!(
            runs.iter().map(|(len, _)| len).sum::<usize>(),
            samples.len()
        );
        let mut state = locked(&self.state);
        if !is_old(at, state.began) {
            state.extend(samples, runs.iter().copied());
            state.keep_newest(AUDIO_FEED_CAPACITY);
        }
    }

    /// Like [`push_captured`](Self::push_captured), but keep at most `max_samples` (the newest):
    /// the oldest samples above that are dropped.
    pub(crate) fn push_keep_newest(&self, samples: &[i16], max_samples: usize, at: Instant) {
        let mut state = locked(&self.state);
        if is_old(at, state.began) {
            return;
        }
        state.extend(samples, [(samples.len(), at)]);
        state.keep_newest(max_samples);
    }

    /// Drop what is queued.
    pub(crate) fn clear(&self) {
        locked(&self.state).clear();
    }

    /// The media of a call that sends from the feed starts, or goes on after a hold: the call
    /// sends nothing that was pushed, or captured, before this. The mute stays.
    #[doc(hidden)]
    pub fn begin(&self) {
        locked(&self.state).begin();
    }

    /// When [`begin`](Self::begin) was last called, or the feed last unmuted: whoever converts samples for the feed drops
    /// what is older, and whatever the conversion remembers of it.
    #[doc(hidden)]
    pub fn began(&self) -> Option<Instant> {
        locked(&self.state).began
    }

    /// The samples queued. It exists so a test can wait until they have been taken.
    #[doc(hidden)]
    pub fn queued(&self) -> usize {
        locked(&self.state).queue.len()
    }

    /// While muted, what is pushed goes out as silence. When the mute ends, nothing that was
    /// pushed, or captured, before that is sent: the 20 ms tick takes samples from the queue all
    /// the while, but there may be more than it has taken.
    pub fn set_muted(&self, muted: bool) {
        let mut state = locked(&self.state);
        if std::mem::replace(&mut state.muted, muted) && !muted {
            state.begin();
        }
    }

    /// The next 20 ms frame: 160 samples from the queue, padded with silence when it holds
    /// fewer, and all silence when muted (the queue is drained all the same).
    #[doc(hidden)]
    pub fn next_frame(&self) -> [i16; FRAME_SAMPLES] {
        self.next_captured().samples
    }

    /// As [`next_frame`](Self::next_frame), with the times at which its samples were captured.
    pub(crate) fn next_captured(&self) -> Captured {
        let mut state = locked(&self.state);
        let mut samples = [0i16; FRAME_SAMPLES];
        let n = state.queue.len().min(FRAME_SAMPLES);
        for (slot, sample) in samples.iter_mut().zip(state.queue.drain(..n)) {
            *slot = sample;
        }
        let mut runs = Vec::new();
        state.take_runs(n, |len, at| runs.push((len, at)));
        if state.muted {
            samples = [0i16; FRAME_SAMPLES];
        }
        Captured { samples, runs }
    }
}

/// The newest picture of a camera, for a call to send. A slot, not a queue: a picture pushed
/// before the last one was taken replaces it. Clones share the slot.
#[derive(Debug, Clone, Default)]
pub struct VideoFeed {
    state: Arc<Mutex<VideoState>>,
}

#[derive(Debug)]
struct VideoState {
    /// The picture in the slot, and when it was captured.
    newest: Option<(Frame, Instant)>,
    enabled: bool,
    /// The call is on hold: as if disabled, whatever `enabled` says.
    held: bool,
    /// When the far end of the call that sends from the feed last came to see it: the video
    /// started or went on, or a switch was set back. No older picture is sent.
    began: Option<Instant>,
    /// The feeds that are filled from this one, which are enabled and disabled with it. Their
    /// locks are taken under this one's, never the other way round.
    fills: Vec<Weak<Mutex<VideoState>>>,
}

impl VideoState {
    /// Bring the feeds that are filled from this one to its switch.
    fn lead(&mut self) {
        let (enabled, began) = (self.enabled, self.began);
        self.fills.retain(|fed| {
            let fed = fed.upgrade();
            if let Some(fed) = &fed {
                locked(fed).follow(enabled, began);
            }
            fed.is_some()
        });
    }

    /// Be enabled or not as the feed is that this one is filled from, and send no picture from
    /// before `began`, when that one was last enabled.
    fn follow(&mut self, enabled: bool, began: Option<Instant>) {
        self.enabled = enabled;
        if !enabled {
            self.newest = None;
        }
        if let Some(began) = began {
            self.begin_at(began);
        }
    }

    /// No picture from before `at` is sent.
    fn begin_at(&mut self, at: Instant) {
        if self.began.is_none_or(|began| began < at) {
            self.began = Some(at);
            self.newest.take_if(|(_, captured)| *captured < at);
        }
    }
}

impl Default for VideoState {
    fn default() -> Self {
        VideoState {
            newest: None,
            enabled: true,
            held: false,
            began: None,
            fills: Vec::new(),
        }
    }
}

impl VideoFeed {
    /// An enabled feed with no picture.
    pub fn new() -> VideoFeed {
        VideoFeed::default()
    }

    /// Offer a picture to be sent in place of the one in the slot. Returns whether it was
    /// taken: `false` for a picture that is not 640x480 I420 (the only size a call carries)
    /// and for any picture while the feed is disabled; both are dropped.
    pub fn push(&self, frame: Frame) -> bool {
        self.push_captured(frame, Instant::now())
    }

    /// Like [`push`](Self::push), of a picture that was captured, or handed to the feed's owner
    /// to convert, at `at`. It is not taken (`false`) when the far end has come to see the feed
    /// meanwhile, and does not replace one that was captured later.
    pub fn push_captured(&self, frame: Frame, at: Instant) -> bool {
        let fits = (frame.width, frame.height) == (PICTURE_WIDTH, PICTURE_HEIGHT)
            && frame.y.len() == (PICTURE_WIDTH * PICTURE_HEIGHT) as usize
            && frame.u.len() == (PICTURE_WIDTH * PICTURE_HEIGHT / 4) as usize
            && frame.v.len() == frame.u.len();
        let mut state = locked(&self.state);
        if !fits || !state.enabled || state.held || is_old(at, state.began) {
            return false;
        }
        if state
            .newest
            .as_ref()
            .is_none_or(|(_, newest)| *newest <= at)
        {
            state.newest = Some((frame, at));
        }
        true
    }

    /// The video of a call that sends from the feed starts, or goes on after a hold: the call
    /// sends no picture captured before this. The switches stay.
    #[doc(hidden)]
    pub fn begin(&self) {
        let mut state = locked(&self.state);
        state.newest = None;
        state.begin_at(Instant::now());
    }

    /// While disabled, nothing is sent and the picture in the slot is dropped. When enabled
    /// again, no picture captured before that is sent, and the next one is a keyframe. The same
    /// holds for the feeds that are filled from this one, when this returns.
    pub fn set_enabled(&self, enabled: bool) {
        let mut state = locked(&self.state);
        if !std::mem::replace(&mut state.enabled, enabled) && enabled {
            state.begin_at(Instant::now());
        }
        if !enabled {
            state.newest = None;
        }
        state.lead();
    }

    /// Whether the feed is enabled, held or not.
    #[doc(hidden)]
    pub fn is_enabled(&self) -> bool {
        locked(&self.state).enabled
    }

    /// `sending`, another feed, is filled from this one: from now on it is enabled and disabled
    /// with it, under this one's lock. So whoever fills it, with a picture that it may have had
    /// for a while, leaves the switch alone and cannot undo it.
    pub(crate) fn fills(&self, sending: &VideoFeed) {
        let mut state = locked(&self.state);
        state.fills.push(Arc::downgrade(&sending.state));
        state.lead();
    }

    /// While held, as while disabled: nothing is sent, the picture in the slot is dropped, and
    /// the first picture after it is a keyframe, and captured after it. Neither switch changes
    /// the other.
    pub(crate) fn set_held(&self, held: bool) {
        let mut state = locked(&self.state);
        if std::mem::replace(&mut state.held, held) && !held {
            state.begin_at(Instant::now());
        }
        if held {
            state.newest = None;
        }
    }

    /// Keeps everyone else from the feed while it lives.
    #[cfg(test)]
    pub(crate) fn lock(&self) -> impl Sized + '_ {
        locked(&self.state)
    }

    /// How many feeds are filled from this one.
    #[cfg(test)]
    pub(crate) fn filled(&self) -> usize {
        locked(&self.state).fills.len()
    }

    #[cfg(test)]
    pub(crate) fn is_held(&self) -> bool {
        locked(&self.state).held
    }

    /// Whether the feed is enabled and not held, and the picture in the slot if there is one (it
    /// leaves the slot).
    #[doc(hidden)]
    pub fn take(&self) -> (bool, Option<Frame>) {
        let (on, newest) = self.take_captured();
        (on, newest.map(|(frame, _)| frame))
    }

    /// As [`take`](Self::take), with the time the picture was captured.
    pub(crate) fn take_captured(&self) -> (bool, Option<(Frame, Instant)>) {
        let mut state = locked(&self.state);
        (state.enabled && !state.held, state.newest.take())
    }
}

/// The live ends of a video stream: where the pictures to send come from instead of the
/// synthetic camera, and where the pictures received go.
#[derive(Clone, Default)]
pub struct VideoIo {
    pub feed: Option<VideoFeed>,
    pub tap: Option<VideoTap>,
}

impl VideoIo {
    /// The same for `call`: its tap is told so ([`tapped_call`]).
    pub(crate) fn of_call(mut self, call: Option<CallId>) -> VideoIo {
        if let Some(call) = call
            && let Some(tap) = self.tap.take()
        {
            self.tap = Some(Arc::new(move |frame| tap_of_call(call, || tap(frame))));
        }
        self
    }
}

impl std::fmt::Debug for VideoIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoIo")
            .field("feed", &self.feed)
            .field("tap", &self.tap.as_ref().map(|_| ".."))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_video_feed_gives_no_picture_and_the_two_switches_are_independent() {
        let feed = VideoFeed::new();
        let picture = || wisesip_video::Camera::frame(1);
        assert!(feed.push(picture()));
        feed.set_held(true);
        assert!(matches!(feed.take(), (false, None)), "the one in the slot");
        assert!(!feed.push(picture()), "a new one");
        feed.set_enabled(false);
        feed.set_enabled(true);
        assert!(!feed.push(picture()), "enabled again, but held");
        feed.set_enabled(false);
        feed.set_held(false);
        assert!(!feed.push(picture()), "no longer held, but disabled");
        feed.set_enabled(true);
        assert!(feed.push(picture()));
        assert!(matches!(feed.take(), (true, Some(_))));
    }

    #[test]
    fn a_call_sends_no_sound_that_was_captured_before_its_media_started() {
        let feed = AudioFeed::new();
        feed.set_muted(true);
        feed.push(&[1; 8]);
        let before = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(1));
        feed.begin();
        assert_eq!(feed.queued(), 0, "what was queued");
        feed.push_captured(&[2; 8], before);
        feed.push_keep_newest(&[3; 8], 8, before);
        assert_eq!(feed.queued(), 0, "what was converted meanwhile");
        feed.push(&[4; 8]);
        assert_eq!(feed.queued(), 8);
        assert_eq!(feed.next_frame(), [0; FRAME_SAMPLES], "still muted");
        feed.set_muted(false);
        feed.push(&[4; 8]);
        assert_eq!(feed.next_frame()[..9], [4, 4, 4, 4, 4, 4, 4, 4, 0]);
    }

    #[test]
    fn a_call_sends_no_picture_that_was_captured_before_its_video_started() {
        let feed = VideoFeed::new();
        let picture = || wisesip_video::Camera::frame(1);
        feed.push(picture());
        let before = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(1));
        feed.begin();
        assert!(matches!(feed.take(), (true, None)), "the one in the slot");
        assert!(!feed.push_captured(picture(), before), "a late one");
        assert!(matches!(feed.take(), (true, None)));
        assert!(feed.push(picture()));
        assert!(matches!(feed.take(), (true, Some(_))));
        // The switches stay.
        feed.set_held(true);
        feed.begin();
        assert!(!feed.push(picture()));
        feed.set_held(false);
        feed.set_enabled(false);
        feed.begin();
        assert!(!feed.push(picture()));
    }

    #[test]
    fn an_unmuted_feed_sends_nothing_from_before_and_unmuting_it_again_drops_nothing() {
        let feed = AudioFeed::new();
        feed.push(&[1; 8]);
        feed.set_muted(false);
        assert_eq!(feed.queued(), 8, "it was not muted");
        feed.set_muted(true);
        feed.push(&[2; AUDIO_FEED_CAPACITY]);
        feed.set_muted(true);
        assert_eq!(feed.queued(), AUDIO_FEED_CAPACITY);
        let before = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(1));
        feed.set_muted(false);
        feed.push_captured(&[3; 8], before);
        feed.push_filtered(&[3; 8], before, &[(8, before)]);
        assert_eq!(feed.queued(), 0);
        feed.push(&[4; 8]);
        feed.set_muted(false);
        assert_eq!(feed.next_frame()[..9], [4, 4, 4, 4, 4, 4, 4, 4, 0]);
    }

    /// A frame may have samples of several pushes in it: each has its own time, also once the
    /// oldest were dropped, and samples that have something older in them have that one's.
    #[test]
    fn each_sample_of_a_frame_is_as_old_as_its_push() {
        let feed = AudioFeed::new();
        let times: Vec<Instant> = (0..4)
            .map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(1));
                Instant::now()
            })
            .collect();
        feed.push_keep_newest(&[1; 50], 1_600, times[0]);
        feed.push_keep_newest(&[2; 50], 1_600, times[2]);
        feed.push_keep_newest(&[3; 50], 120, times[1]);
        let runs = [(0, times[0]), (10, times[0]), (40, times[3])];
        feed.push_filtered(&[4; 50], times[3], &runs);
        let captured = feed.next_captured();
        let since = |at: Option<Instant>| {
            let frame = captured.since(at);
            [1, 2, 3, 4].map(|n| frame.iter().filter(|s| **s == n).count())
        };
        assert_eq!(since(None), [20, 50, 50, 40]);
        assert_eq!(since(Some(times[0])), [20, 50, 50, 40]);
        assert_eq!(since(Some(times[1])), [0, 50, 50, 30]);
        assert_eq!(since(Some(times[2])), [0, 50, 0, 30]);
        assert_eq!(since(Some(times[3])), [0, 0, 0, 30]);
        // The rest, which is of the last push, and silence.
        let rest = feed.next_captured();
        assert_eq!(
            rest.since(Some(times[3]))[..11],
            [4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 0]
        );
        assert_eq!(rest.runs, [(10, times[3])]);
    }

    /// Switched on, or no longer held: no older picture, not even one that is still being
    /// converted. The same again drops nothing.
    #[test]
    fn a_camera_that_is_seen_again_sends_no_picture_from_before() {
        type Switch = fn(&VideoFeed, bool);
        let switches: [Switch; 2] = [VideoFeed::set_enabled, |feed, on| feed.set_held(!on)];
        for switch in switches {
            let feed = VideoFeed::new();
            let picture = || wisesip_video::Camera::frame(1);
            feed.push(picture());
            switch(&feed, true);
            assert!(feed.take().1.is_some(), "it was on");
            switch(&feed, false);
            let before = Instant::now();
            std::thread::sleep(std::time::Duration::from_millis(1));
            switch(&feed, true);
            assert!(!feed.push_captured(picture(), before));
            assert!(feed.push(picture()));
            switch(&feed, true);
            assert!(feed.take().1.is_some());
        }
    }

    /// Of what is in the slot, the old picture goes and the new one stays.
    #[test]
    fn a_feed_that_follows_another_keeps_only_a_picture_from_after_the_switch() {
        let feed = VideoFeed::new();
        let pause = || std::thread::sleep(std::time::Duration::from_millis(1));
        let switched = Instant::now();
        pause();
        feed.push(wisesip_video::Camera::frame(1));
        locked(&feed.state).follow(true, Some(switched));
        assert!(feed.take().1.is_some(), "a new one");
        feed.push(wisesip_video::Camera::frame(2));
        pause();
        locked(&feed.state).follow(true, Some(Instant::now()));
        assert!(feed.take().1.is_none(), "an old one");
    }

    /// A camera that was switched on before the video started takes nothing back.
    #[test]
    fn what_a_feed_sends_from_is_never_put_back() {
        let feed = VideoFeed::new();
        let earlier = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(1));
        let before = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(1));
        feed.begin();
        locked(&feed.state).follow(true, Some(earlier));
        assert!(!feed.push_captured(wisesip_video::Camera::frame(1), before));
        locked(&feed.state).follow(false, None);
        assert!(!feed.push(wisesip_video::Camera::frame(1)));
    }

    #[test]
    fn a_tap_is_told_the_call_and_when_its_frame_was_received() {
        let before = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert_eq!(tapped_call(), None);
        let told = || (tapped_call(), tapped_at() == before);
        tap_received(Some(before), || {
            assert_eq!(told(), (None, true));
            tap_of_call(CallId(7), || assert_eq!(told(), (Some(CallId(7)), true)));
            assert_eq!(told(), (None, true));
        });
        assert_eq!(told(), (None, false));
        let io = VideoIo {
            feed: None,
            tap: Some(Arc::new(|_| assert_eq!(tapped_call(), Some(CallId(8))))),
        };
        let tap = io.of_call(Some(CallId(8))).tap.unwrap();
        tap(&wisesip_video::Camera::frame(1));
        assert!(
            VideoIo {
                feed: None,
                tap: Some(tap)
            }
            .of_call(None)
            .tap
            .is_some()
        );
    }

    #[test]
    fn a_picture_captured_earlier_does_not_replace_a_newer_one() {
        let feed = VideoFeed::new();
        let before = Instant::now();
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(feed.push(wisesip_video::Camera::frame(2)));
        assert!(feed.push_captured(wisesip_video::Camera::frame(1), before));
        let (_, newest) = feed.take();
        assert_eq!(newest.unwrap(), wisesip_video::Camera::frame(2));
    }

    #[test]
    fn push_keep_newest_drops_the_oldest_samples_above_the_limit() {
        let feed = AudioFeed::new();
        feed.push_keep_newest(&[1, 2, 3], 4, Instant::now());
        feed.push_keep_newest(&[4, 5, 6], 4, Instant::now());
        assert_eq!(feed.queued(), 4);
        let frame = feed.next_frame();
        assert_eq!(&frame[..5], &[3, 4, 5, 6, 0]);
        assert_eq!(feed.queued(), 0);
    }
}
