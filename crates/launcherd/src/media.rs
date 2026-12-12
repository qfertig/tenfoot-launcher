//! Basic now playing (plan amendments "Now playing"; themes-and-shells brief
//! §5): what the system's media sessions play, for the home screens, and the
//! player's buttons. Rule 1: only the daemon reads other programs' state.
//!
//! One worker thread owns the platform's [`MediaSessions`]; the run loop only
//! sends it [`MediaCommand`]s and never waits for it, so the heartbeat is never
//! held up by a slow media call. The worker answers with `nowPlaying` through
//! the run loop's job channel, only when what the screen shows changed.
//!
//! Nothing runs while "Show what's playing" is off (rule 5): no events, no
//! poll, no picture. While it is on the worker waits for Windows' events
//! (session, media-property, playback-info and timeline changes); only where events
//! cannot be had does it look every [`POLL`], and then only while the home
//! screen shows.
//!
//! The album art is written as a small JPEG in `<config>/cache/now-playing/`,
//! a new name for each track (the UI's picture cache keys on the path), and
//! the old file is deleted.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use launcher_core::protocol::{DaemonMessage, MediaRequest, NowPlaying};

use crate::ipc::{Incoming, JobDone};
use crate::platform::{MediaChanged, MediaSessions, MediaSnapshot, PlaybackState};

/// How often the worker looks when Windows gives no events (home screen only).
pub const POLL: Duration = Duration::from_secs(5);
/// Events come in bursts (a new track changes the title, the artist, the
/// art and the buttons one after the other): one read after the burst.
pub const SETTLE: Duration = Duration::from_millis(150);
/// The longest a burst is waited for: a player that keeps sending events
/// (a timeline every 100 ms) must not hold back the read or a button press.
pub const SETTLE_MAX: Duration = Duration::from_millis(500);
/// A player's new position this close to where the count says is not sent
/// again: the screen counts on by itself (rule 5: no redraw each second).
pub const POSITION_SLACK_MS: u64 = 1_500;

fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Where a shown song is at `now`: counted on from its time while it plays.
fn counted_on(s: &NowPlaying, now: u64) -> Option<u64> {
    let position = s.position_ms?;
    let since = match (s.playing, s.position_at) {
        (true, Some(at)) => now.saturating_sub(at),
        _ => 0,
    };
    Some(position.saturating_add(since).min(s.duration_ms.unwrap_or(u64::MAX)))
}

/// The same song in the same state, perhaps at another position.
fn same_but_position(a: &NowPlaying, b: &NowPlaying) -> bool {
    let strip = |s: &NowPlaying| NowPlaying { position_ms: None, position_at: None, ..s.clone() };
    strip(a) == strip(b)
}

/// The commands of one burst, starting with `first`: events closer than
/// [`SETTLE`] are one read, for at most [`SETTLE_MAX`].
fn settle(rx: &Receiver<MediaCommand>, first: MediaCommand) -> Vec<MediaCommand> {
    let mut commands = vec![first];
    if first != MediaCommand::Changed {
        return commands;
    }
    let until = std::time::Instant::now() + SETTLE_MAX;
    loop {
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(SETTLE.min(left)) {
            Ok(MediaCommand::Changed) => {}
            Ok(next) => commands.push(next),
            Err(_) => break,
        }
    }
    commands
}
/// The album art's longest side, in pixels.
pub const ART_SIZE: u32 = 256;
/// The album art's JPEG quality: a cover is a photo, and a JPEG of it is a
/// fraction of a PNG's size on a small flash drive.
pub const ART_QUALITY: u8 = 85;
/// A thumbnail larger than this is not read.
pub const MAX_ART_BYTES: usize = 8 << 20;

/// What the run loop asks of the worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCommand {
    /// "Show what's playing" turned on or off.
    Show(bool),
    /// The home screen shows (or an app is in front): only the poll cares.
    AtHome(bool),
    /// A player button.
    Control(MediaRequest),
    /// Windows said something changed (or the poll is due).
    Changed,
}

/// The run loop's end of the worker. The default has no worker (tests, a
/// platform without media sessions): commands go nowhere.
#[derive(Clone, Debug, Default)]
pub struct MediaLink(Option<Sender<MediaCommand>>);

impl MediaLink {
    pub fn send(&self, command: MediaCommand) {
        if let Some(tx) = &self.0 {
            let _ = tx.send(command);
        }
    }

    /// A link whose commands a test reads.
    pub fn for_test() -> (MediaLink, Receiver<MediaCommand>) {
        let (tx, rx) = channel();
        (MediaLink(Some(tx)), rx)
    }
}

/// The track a picture belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Track {
    source: String,
    title: String,
    artist: String,
    album: String,
}

impl Track {
    fn of(s: &MediaSnapshot) -> Track {
        Track { source: s.source.clone(), title: s.title.clone(), artist: s.artist.clone(), album: s.album.clone() }
    }
}

fn text(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// What the screen shows for a session: nothing when it is stopped, closed
/// or has no title (a browser tab that only holds a media session).
pub fn now_playing(s: &MediaSnapshot, art: Option<&Path>) -> Option<NowPlaying> {
    let playing = match s.state {
        PlaybackState::Playing => true,
        PlaybackState::Paused => false,
        PlaybackState::Stopped => return None,
    };
    Some(NowPlaying {
        source: text(&s.source),
        title: Some(text(&s.title)?),
        artist: text(&s.artist),
        album: text(&s.album),
        art: art.map(|p| p.display().to_string()),
        playing,
        can_play_pause: s.can_play_pause,
        can_next: s.can_next,
        can_previous: s.can_previous,
        can_seek: s.can_seek,
        position_ms: s.timeline.map(|t| t.position_ms.min(t.duration_ms)),
        duration_ms: s.timeline.map(|t| t.duration_ms),
        position_at: s.timeline.and_then(|t| t.at_unix_ms),
        ..NowPlaying::default()
    })
}

/// The album art as a JPEG of at most [`ART_SIZE`] pixels (see-through parts
/// go black); `None` when the bytes are not a picture.
pub fn small_art(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > MAX_ART_BYTES {
        return None;
    }
    let picture = image::load_from_memory(bytes).ok()?;
    let picture = if picture.width() > ART_SIZE || picture.height() > ART_SIZE {
        picture.thumbnail(ART_SIZE, ART_SIZE)
    } else {
        picture
    };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, ART_QUALITY).encode_image(&picture.to_rgb8()).ok()?;
    Some(out)
}

/// The worker's state and rules, without the thread (tests drive it directly).
pub struct Worker {
    sessions: Arc<dyn MediaSessions>,
    art_dir: PathBuf,
    changed: MediaChanged,
    on: bool,
    at_home: bool,
    /// Windows gives events (`watch` worked).
    events: bool,
    /// What the screen shows now (`None`: nothing).
    shown: Option<NowPlaying>,
    /// The track whose picture is on disk, and its file.
    art: Option<(Track, Option<PathBuf>)>,
    next_art: u64,
    /// The player's own position and time at the last read, before the
    /// worker moved the anchor (pause or play with no new timeline).
    raw_position: (Option<u64>, Option<u64>),
    /// The clock (unix ms); tests set their own.
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// The worker's last trouble, said once in the log.
    pub log: Vec<String>,
}

impl Worker {
    /// `changed` is what the platform calls on an event (it sends
    /// [`MediaCommand::Changed`] to the worker's own channel).
    pub fn new(sessions: Arc<dyn MediaSessions>, art_dir: PathBuf, changed: MediaChanged) -> Worker {
        // Pictures left by an earlier run.
        remove_art_files(&art_dir);
        Worker {
            sessions,
            art_dir,
            changed,
            on: false,
            at_home: true,
            events: false,
            shown: None,
            art: None,
            next_art: 0,
            raw_position: (None, None),
            now: Arc::new(system_now_ms),
            log: Vec::new(),
        }
    }

    /// How long the worker may wait for the next command before it looks
    /// itself (`None`: wait for a command).
    pub fn poll_every(&self) -> Option<Duration> {
        (self.on && !self.events && self.at_home).then_some(POLL)
    }

    /// One command. Returns the `nowPlaying` message when what the screen
    /// shows changed.
    pub fn handle(&mut self, command: MediaCommand) -> Option<DaemonMessage> {
        match command {
            MediaCommand::Show(true) if !self.on => {
                self.on = true;
                match self.sessions.watch(self.changed.clone()) {
                    Ok(()) => self.events = true,
                    Err(why) => {
                        self.events = false;
                        self.log
                            .push(format!("now playing: no events from Windows ({why}); looking every 5 s at home"));
                        self.log.push(crate::supervisor::missing_line(
                            "Windows media session events",
                            "use Windows 10 1809 or later with the Windows Audio service running; until then the home screen looks every 5 s",
                        ));
                    }
                }
                self.refresh()
            }
            MediaCommand::Show(false) if self.on => {
                self.on = false;
                if self.events {
                    self.sessions.unwatch();
                }
                self.events = false;
                self.clear_art();
                self.shown = None;
                self.raw_position = (None, None);
                Some(DaemonMessage::NowPlaying { session: None })
            }
            MediaCommand::Show(_) => None,
            MediaCommand::AtHome(home) => {
                let was = self.at_home;
                self.at_home = home;
                // Coming home with only the poll: look now, not in 5 s.
                (home && !was && self.on && !self.events).then(|| self.refresh()).flatten()
            }
            MediaCommand::Control(request) => {
                if !self.on {
                    return None;
                }
                if let Err(why) = self.sessions.control(request) {
                    self.log.push(format!("now playing: {request:?} did not work ({why})"));
                }
                // Without events the screen would wait for the poll.
                if self.events { None } else { self.refresh() }
            }
            MediaCommand::Changed => {
                if self.on {
                    self.refresh()
                } else {
                    None
                }
            }
        }
    }

    fn refresh(&mut self) -> Option<DaemonMessage> {
        let snapshot = match self.sessions.current() {
            Ok(s) => s,
            Err(why) => {
                // Said once, not at every look.
                let line = format!("now playing: the media sessions could not be read ({why})");
                if self.log.last() != Some(&line) {
                    self.log.push(line);
                }
                None
            }
        };
        let mut session = snapshot.as_ref().and_then(|s| {
            let art = self.art_for(s);
            now_playing(s, art.as_deref())
        });
        if session.is_none() {
            self.clear_art();
        }
        let now = (self.now)();
        let raw = session.as_ref().map_or((None, None), |s| (s.position_ms, s.position_at));
        let same_timeline = raw == self.raw_position;
        self.raw_position = raw;
        if let (Some(new), Some(old)) = (session.as_mut(), self.shown.as_ref()) {
            // Paused or played with the player's timeline unchanged: the
            // place it stopped (pause) or the time it went on (play).
            let flipped = new.playing != old.playing
                && same_but_position(&NowPlaying { playing: old.playing, ..new.clone() }, old);
            if flipped && same_timeline && new.position_ms.is_some() {
                new.position_ms = counted_on(old, now);
                new.position_at = Some(now);
            }
            // The player's routine update, where the count already is.
            if same_but_position(new, old)
                && let (Some(want), Some(got)) = (counted_on(old, now), counted_on(new, now))
                && want.abs_diff(got) <= POSITION_SLACK_MS
            {
                return None;
            }
        }
        if session == self.shown {
            return None;
        }
        self.shown.clone_from(&session);
        Some(DaemonMessage::NowPlaying { session })
    }

    /// The picture for this track: the one on disk, or a new one.
    fn art_for(&mut self, s: &MediaSnapshot) -> Option<PathBuf> {
        let track = Track::of(s);
        if let Some((t, file)) = &self.art
            && *t == track
        {
            return file.clone();
        }
        self.clear_art();
        let file = self.sessions.thumbnail().as_deref().and_then(small_art).and_then(|jpeg| {
            self.next_art += 1;
            let path = self.art_dir.join(format!("art-{}.jpg", self.next_art));
            std::fs::create_dir_all(&self.art_dir).ok()?;
            match std::fs::write(&path, jpeg) {
                Ok(()) => Some(path),
                Err(e) => {
                    self.log.push(format!("now playing: the album art was not saved ({e})"));
                    None
                }
            }
        });
        self.art = Some((track, file.clone()));
        file
    }

    fn clear_art(&mut self) {
        if let Some((_, Some(file))) = self.art.take() {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn remove_art_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // `.png`: the pictures of an older version.
        if name.starts_with("art-") && (name.ends_with(".jpg") || name.ends_with(".png")) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Starts the worker thread. Its messages reach the run loop as jobs.
pub fn start(sessions: Arc<dyn MediaSessions>, art_dir: PathBuf, incoming: Sender<Incoming>) -> MediaLink {
    let (tx, rx) = channel::<MediaCommand>();
    let events = tx.clone();
    let changed: MediaChanged = Arc::new(move || {
        let _ = events.send(MediaCommand::Changed);
    });
    let spawned = std::thread::Builder::new().name("now-playing".into()).spawn(move || {
        let mut worker = Worker::new(sessions, art_dir, changed);
        let mut logged = 0;
        loop {
            let command = match worker.poll_every() {
                Some(every) => match rx.recv_timeout(every) {
                    Ok(c) => c,
                    Err(RecvTimeoutError::Timeout) => MediaCommand::Changed,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(c) => c,
                    Err(_) => return,
                },
            };
            // A burst of events becomes one read.
            let commands = settle(&rx, command);
            let mut messages: Vec<DaemonMessage> = commands.into_iter().filter_map(|c| worker.handle(c)).collect();
            // Only the last answer counts.
            let last = messages.pop();
            for line in worker.log.iter().skip(logged) {
                if line.starts_with("MISSING:") {
                    println!("{line}");
                } else {
                    eprintln!("launcherd: {line}");
                }
            }
            logged = worker.log.len();
            if let Some(message) = last {
                let done = JobDone { messages: vec![message], ..JobDone::default() };
                if incoming.send(Incoming::JobDone(done)).is_err() {
                    return;
                }
            }
        }
    });
    match spawned {
        Ok(_) => MediaLink(Some(tx)),
        Err(e) => {
            eprintln!("launcherd: what is playing cannot be watched ({e}); the home screen shows none");
            MediaLink::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Timeline;
    use crate::platform::fake::media::FakeMediaSessions;

    fn song(title: &str, state: PlaybackState) -> MediaSnapshot {
        MediaSnapshot {
            source: "Spotify.exe".into(),
            title: title.into(),
            artist: "The Band".into(),
            album: "The Album".into(),
            state,
            can_play_pause: true,
            can_next: true,
            can_previous: false,
            can_seek: false,
            timeline: None,
        }
    }

    fn at(position_ms: u64, duration_ms: u64, at_unix_ms: Option<u64>) -> Option<Timeline> {
        Some(Timeline { position_ms, duration_ms, at_unix_ms })
    }

    #[test]
    fn the_songs_position_goes_to_the_screen_and_each_new_one_is_sent() {
        let (fake, mut w, _dir) = rig("position");
        let t = 1_796_000_000_000;
        clock(&mut w, t);
        let mut s = crate::platform::fake::media::sample_song(t);
        fake.set(Some(s.clone()), None);
        let shown = session(w.handle(MediaCommand::Show(true))).flatten().unwrap();
        assert_eq!((shown.position_ms, shown.duration_ms, shown.position_at), (Some(61_500), Some(215_000), Some(t)));
        // The player moved on (a seek): a new message.
        clock(&mut w, t + 30_000);
        s.timeline = at(120_000, 215_000, Some(t + 30_000));
        fake.change(Some(s.clone()), None);
        let moved = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!((moved.position_ms, moved.position_at), (Some(120_000), Some(t + 30_000)));
        assert_eq!(session(w.handle(MediaCommand::Changed)), None, "the same position: nothing");
        // Paused: the position stays where the player left it.
        s.state = PlaybackState::Paused;
        fake.change(Some(s.clone()), None);
        let paused = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert!(!paused.playing);
        assert_eq!(paused.position_ms, Some(120_000));
        // A position past the end is the end; a player without a clock gives no time.
        s.timeline = at(300_000, 215_000, None);
        fake.change(Some(s.clone()), None);
        let end = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!((end.position_ms, end.duration_ms, end.position_at), (Some(215_000), Some(215_000), None));
        // No timeline: no position at all.
        s.timeline = None;
        fake.change(Some(s), None);
        let unknown = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!((unknown.position_ms, unknown.duration_ms, unknown.position_at), (None, None, None));
    }

    fn clock(w: &mut Worker, now: u64) {
        w.now = Arc::new(move || now);
    }

    /// A player that does not move its timeline on pause or play (review
    /// finding 4): the worker moves the anchor itself, so the line neither
    /// jumps back on pause nor ahead by the pause on play.
    #[test]
    fn pause_and_play_without_a_new_timeline_keep_the_place() {
        let (fake, mut w, _dir) = rig("pause-anchor");
        let t = 1_796_000_000_000;
        clock(&mut w, t);
        let mut s = song("Song", PlaybackState::Playing);
        s.timeline = at(60_000, 200_000, Some(t));
        fake.set(Some(s.clone()), None);
        assert!(session(w.handle(MediaCommand::Show(true))).flatten().is_some());
        // Paused 10 s in, the player's timeline unchanged.
        clock(&mut w, t + 10_000);
        s.state = PlaybackState::Paused;
        fake.change(Some(s.clone()), None);
        let paused = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!((paused.playing, paused.position_ms, paused.position_at), (false, Some(70_000), Some(t + 10_000)));
        // Played again 10 s later, still the same timeline: from where it stopped.
        clock(&mut w, t + 20_000);
        s.state = PlaybackState::Playing;
        fake.change(Some(s.clone()), None);
        let played = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!((played.playing, played.position_ms, played.position_at), (true, Some(70_000), Some(t + 20_000)));
        // A player that does give a new timeline on pause: its word counts.
        clock(&mut w, t + 30_000);
        s.state = PlaybackState::Paused;
        s.timeline = at(79_000, 200_000, Some(t + 29_900));
        fake.change(Some(s), None);
        let own = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!((own.position_ms, own.position_at), (Some(79_000), Some(t + 29_900)));
    }

    /// Review finding 6: a player's routine timeline update that matches the
    /// count on is not sent (no message and redraw every second); a seek is.
    #[test]
    fn a_position_where_the_count_says_is_not_sent_again() {
        let (fake, mut w, _dir) = rig("drift");
        let t = 1_796_000_000_000;
        clock(&mut w, t);
        let mut s = song("Song", PlaybackState::Playing);
        s.timeline = at(60_000, 200_000, Some(t));
        fake.set(Some(s.clone()), None);
        assert!(session(w.handle(MediaCommand::Show(true))).flatten().is_some());
        clock(&mut w, t + 10_000);
        s.timeline = at(70_500, 200_000, Some(t + 10_000));
        fake.change(Some(s.clone()), None);
        assert_eq!(session(w.handle(MediaCommand::Changed)), None, "half a second off the count: not sent");
        s.timeline = at(68_000, 200_000, Some(t + 10_000));
        fake.change(Some(s.clone()), None);
        let back = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!(back.position_ms, Some(68_000), "2 s back (a seek): sent");
        s.timeline = at(150_000, 200_000, Some(t + 10_000));
        fake.change(Some(s), None);
        let seek = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!(seek.position_ms, Some(150_000), "a seek ahead: sent");
    }

    /// A song after another whose player still gives the old timeline keeps
    /// the player's own time: only a pause or a play of the same song moves
    /// the anchor.
    #[test]
    fn a_new_song_does_not_take_the_old_songs_anchor() {
        let (fake, mut w, _dir) = rig("new-song-anchor");
        let t = 1_796_000_000_000;
        clock(&mut w, t);
        let mut a = song("A", PlaybackState::Paused);
        a.timeline = at(60_000, 200_000, Some(t));
        fake.set(Some(a.clone()), None);
        assert!(session(w.handle(MediaCommand::Show(true))).flatten().is_some());
        clock(&mut w, t + 10_000);
        let b = MediaSnapshot { timeline: a.timeline, ..song("B", PlaybackState::Playing) };
        fake.change(Some(b), None);
        let shown = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert_eq!((shown.title.as_deref(), shown.position_ms, shown.position_at), (Some("B"), Some(60_000), Some(t)));
    }

    /// The sessions failing to read is said once, not at every look.
    #[test]
    fn a_failing_read_is_logged_once() {
        let (fake, mut w, _dir) = rig("read-fails");
        fake.set(Some(song("Song", PlaybackState::Playing)), None);
        assert!(session(w.handle(MediaCommand::Show(true))).flatten().is_some());
        fake.fail_reads(Some("the service stopped"));
        assert_eq!(session(w.handle(MediaCommand::Changed)), Some(None), "the card hides");
        assert_eq!(w.handle(MediaCommand::Changed), None);
        let said = w.log.iter().filter(|l| l.contains("could not be read (the service stopped)")).count();
        assert_eq!(said, 1, "{:?}", w.log);
    }

    /// The previous and seek buttons a player offers reach the screen.
    #[test]
    fn the_players_buttons_reach_the_screen() {
        let s = MediaSnapshot { can_previous: true, can_seek: true, ..song("Song", PlaybackState::Playing) };
        let shown = now_playing(&s, None).unwrap();
        assert!(shown.can_previous && shown.can_seek);
        let s = MediaSnapshot { can_play_pause: false, can_next: false, ..s };
        let shown = now_playing(&s, None).unwrap();
        assert!(!shown.can_play_pause && !shown.can_next);
    }

    /// Review finding 5: a player that never stops sending events still gets
    /// read, and other commands wait at most the cap.
    #[test]
    fn a_stream_of_events_settles_within_the_cap() {
        let (tx, rx) = channel();
        let sender = std::thread::spawn(move || {
            for i in 0..40 {
                let command =
                    if i == 3 { MediaCommand::Control(MediaRequest::PlayPause) } else { MediaCommand::Changed };
                if tx.send(command).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = std::time::Instant::now();
        let commands = settle(&rx, MediaCommand::Changed);
        let took = started.elapsed();
        assert!(took < SETTLE_MAX + Duration::from_millis(250), "settled in {took:?}");
        assert!(commands.contains(&MediaCommand::Control(MediaRequest::PlayPause)), "the button press is kept");
        drop(rx);
        let _ = sender.join();
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(w, h, image::Rgb([200, 40, 90]))
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("a picture");
        out.into_inner()
    }

    fn rig(tag: &str) -> (Arc<FakeMediaSessions>, Worker, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tenfoot-media-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fake = Arc::new(FakeMediaSessions::default());
        let worker = Worker::new(fake.clone(), dir.clone(), Arc::new(|| {}));
        (fake, worker, dir)
    }

    fn session(m: Option<DaemonMessage>) -> Option<Option<NowPlaying>> {
        match m {
            Some(DaemonMessage::NowPlaying { session }) => Some(session),
            None => None,
            Some(other) => panic!("not nowPlaying: {other:?}"),
        }
    }

    #[test]
    fn nothing_runs_while_the_setting_is_off() {
        let (fake, mut w, _dir) = rig("off");
        fake.set(Some(song("Song", PlaybackState::Playing)), Some(png(8, 8)));
        assert_eq!(session(w.handle(MediaCommand::Changed)), None);
        assert_eq!(session(w.handle(MediaCommand::Control(MediaRequest::PlayPause))), None);
        assert_eq!(session(w.handle(MediaCommand::AtHome(true))), None);
        assert_eq!(fake.counts(), (0, 0, 0, 0), "no watch, no read, no picture");
        assert!(fake.controls().is_empty());
        assert_eq!(w.poll_every(), None);
    }

    #[test]
    fn turning_it_on_watches_and_sends_what_plays_with_its_picture() {
        let (fake, mut w, dir) = rig("on");
        fake.set(Some(song("Song", PlaybackState::Playing)), Some(png(600, 300)));
        let shown = session(w.handle(MediaCommand::Show(true))).expect("a message").expect("a session");
        assert!(fake.watching());
        assert_eq!(shown.title.as_deref(), Some("Song"));
        assert_eq!(shown.artist.as_deref(), Some("The Band"));
        assert_eq!(shown.album.as_deref(), Some("The Album"));
        assert_eq!(shown.source.as_deref(), Some("Spotify.exe"));
        assert!(shown.playing && shown.can_play_pause && shown.can_next && !shown.can_previous);
        let art = PathBuf::from(shown.art.expect("a picture"));
        assert!(art.starts_with(&dir));
        assert_eq!(art.extension().and_then(|e| e.to_str()), Some("jpg"));
        let bytes = std::fs::read(&art).expect("the file");
        assert_eq!(image::guess_format(&bytes).ok(), Some(image::ImageFormat::Jpeg), "a JPEG, not a PNG");
        let picture = image::load_from_memory(&bytes).expect("a JPEG");
        assert_eq!((picture.width(), picture.height()), (ART_SIZE, ART_SIZE / 2), "small, same shape");
        assert_eq!(w.poll_every(), None, "events: no poll");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A photo-like cover (every pixel different) stays small on the flash
    /// drive: as a PNG it was about 157 KB a track.
    #[test]
    fn album_art_is_a_small_jpeg() {
        // Soft shapes with a little grain, like a photo.
        let cover = image::RgbImage::from_fn(600, 600, |x, y| {
            let grain = ((x * 7919 + y * 104_729) % 13) as u8;
            image::Rgb([(x / 3) as u8 + grain, (y / 3) as u8 + grain, ((x + y) / 5) as u8 + grain])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        cover.write_to(&mut png, image::ImageFormat::Png).expect("a picture");
        let small = small_art(png.get_ref()).expect("a picture");
        assert_eq!(image::guess_format(&small).ok(), Some(image::ImageFormat::Jpeg));
        let mut as_png = std::io::Cursor::new(Vec::new());
        image::load_from_memory(&small).unwrap().write_to(&mut as_png, image::ImageFormat::Png).unwrap();
        assert!(small.len() * 3 < as_png.get_ref().len(), "{} bytes, {} as a PNG", small.len(), as_png.get_ref().len());
        assert!(small.len() < 40_000, "{} bytes", small.len());
        // A picture with see-through parts is still a picture.
        let clear = image::RgbaImage::from_pixel(50, 50, image::Rgba([10, 200, 90, 0]));
        let mut png = std::io::Cursor::new(Vec::new());
        clear.write_to(&mut png, image::ImageFormat::Png).expect("a picture");
        assert!(small_art(png.get_ref()).is_some());
        assert_eq!(small_art(b"not a picture"), None);
    }

    #[test]
    fn a_new_track_gets_a_new_picture_and_the_old_one_goes() {
        let (fake, mut w, dir) = rig("track");
        fake.set(Some(song("One", PlaybackState::Playing)), Some(png(8, 8)));
        let first = session(w.handle(MediaCommand::Show(true))).flatten().unwrap().art.unwrap();
        // Pause: the same track keeps its picture (no new read).
        fake.change(Some(song("One", PlaybackState::Paused)), Some(png(8, 8)));
        let paused = session(w.handle(MediaCommand::Changed)).flatten().unwrap();
        assert!(!paused.playing);
        assert_eq!(paused.art.as_deref(), Some(first.as_str()));
        assert_eq!(fake.counts().3, 1, "the picture is read once per track");
        fake.change(Some(song("Two", PlaybackState::Playing)), Some(png(8, 8)));
        let second = session(w.handle(MediaCommand::Changed)).flatten().unwrap().art.unwrap();
        assert_ne!(first, second, "a new file name, so the screen does not keep the old picture");
        assert!(!Path::new(&first).exists(), "the old picture is deleted");
        assert!(Path::new(&second).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_new_sends_nothing() {
        let (fake, mut w, _dir) = rig("same");
        fake.set(Some(song("Song", PlaybackState::Playing)), None);
        assert!(session(w.handle(MediaCommand::Show(true))).is_some());
        assert_eq!(session(w.handle(MediaCommand::Changed)), None);
        assert_eq!(session(w.handle(MediaCommand::Show(true))), None, "already on");
    }

    #[test]
    fn stopped_closed_or_untitled_sessions_hide_the_card() {
        let (fake, mut w, dir) = rig("hide");
        fake.set(Some(song("Song", PlaybackState::Playing)), Some(png(8, 8)));
        let art = session(w.handle(MediaCommand::Show(true))).flatten().unwrap().art.unwrap();
        fake.change(Some(song("Song", PlaybackState::Stopped)), None);
        assert_eq!(session(w.handle(MediaCommand::Changed)), Some(None));
        assert!(!Path::new(&art).exists(), "no picture is kept for nothing");
        fake.change(Some(song("   ", PlaybackState::Playing)), None);
        assert_eq!(session(w.handle(MediaCommand::Changed)), None, "still nothing: no message");
        fake.change(None, None);
        assert_eq!(session(w.handle(MediaCommand::Changed)), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn turning_it_off_stops_watching_hides_the_card_and_deletes_the_picture() {
        let (fake, mut w, dir) = rig("toff");
        fake.set(Some(song("Song", PlaybackState::Playing)), Some(png(8, 8)));
        let art = session(w.handle(MediaCommand::Show(true))).flatten().unwrap().art.unwrap();
        assert_eq!(session(w.handle(MediaCommand::Show(false))), Some(None));
        assert!(!fake.watching());
        assert_eq!(fake.counts().1, 1);
        assert!(!Path::new(&art).exists());
        let reads = fake.counts().2;
        fake.change(Some(song("Other", PlaybackState::Playing)), None);
        assert_eq!(session(w.handle(MediaCommand::Changed)), None);
        assert_eq!(fake.counts().2, reads, "no read while off");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_buttons_reach_the_session_only_while_on() {
        let (fake, mut w, _dir) = rig("buttons");
        fake.set(Some(song("Song", PlaybackState::Playing)), None);
        w.handle(MediaCommand::Show(true));
        for r in [MediaRequest::PlayPause, MediaRequest::Next, MediaRequest::Previous] {
            w.handle(MediaCommand::Control(r));
        }
        assert_eq!(fake.controls(), [MediaRequest::PlayPause, MediaRequest::Next, MediaRequest::Previous]);
    }

    #[test]
    fn without_events_it_looks_every_five_seconds_but_only_at_home() {
        let dir = std::env::temp_dir().join(format!("tenfoot-media-poll-{}", std::process::id()));
        let fake = Arc::new(FakeMediaSessions::without_events("not here"));
        let mut w = Worker::new(fake.clone(), dir, Arc::new(|| {}));
        assert_eq!(w.poll_every(), None, "off: nothing");
        fake.set(Some(song("Song", PlaybackState::Playing)), None);
        assert!(session(w.handle(MediaCommand::Show(true))).flatten().is_some());
        assert_eq!(w.poll_every(), Some(POLL));
        w.handle(MediaCommand::AtHome(false));
        assert_eq!(w.poll_every(), None, "an app in front: no poll");
        fake.set(Some(song("Next", PlaybackState::Playing)), None);
        let back = session(w.handle(MediaCommand::AtHome(true))).flatten().unwrap();
        assert_eq!(back.title.as_deref(), Some("Next"), "coming home looks at once");
        assert!(w.log.iter().any(|l| l.contains("no events")));
    }

    #[test]
    fn the_thread_answers_through_the_run_loop_and_events_reach_it() {
        let dir = std::env::temp_dir().join(format!("tenfoot-media-thread-{}", std::process::id()));
        let fake = Arc::new(FakeMediaSessions::default());
        let (tx, rx) = channel();
        let link = start(fake.clone(), dir.clone(), tx);
        let next = || match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Incoming::JobDone(done)) => done.messages,
            other => panic!("expected a job: {other:?}"),
        };
        fake.set(Some(song("Song", PlaybackState::Playing)), None);
        link.send(MediaCommand::Show(true));
        assert!(
            matches!(&next()[..], [DaemonMessage::NowPlaying { session: Some(s) }] if s.title.as_deref() == Some("Song"))
        );
        // A burst of events: one answer.
        fake.change(Some(song("Two", PlaybackState::Playing)), None);
        fake.change(Some(song("Three", PlaybackState::Playing)), None);
        assert!(
            matches!(&next()[..], [DaemonMessage::NowPlaying { session: Some(s) }] if s.title.as_deref() == Some("Three"))
        );
        link.send(MediaCommand::Show(false));
        assert!(matches!(&next()[..], [DaemonMessage::NowPlaying { session: None }]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pictures_are_made_small_and_junk_is_refused() {
        let small = small_art(&png(1000, 1000)).expect("a picture");
        let back = image::load_from_memory(&small).unwrap();
        assert_eq!((back.width(), back.height()), (ART_SIZE, ART_SIZE));
        assert_eq!(small_art(b"not a picture"), None);
        assert_eq!(small_art(&[]), None);
    }

    #[test]
    fn emoji_and_long_titles_pass_unchanged() {
        let mut s = song("🎵 夜に駆ける — a very long title that goes on and on and on", PlaybackState::Playing);
        s.artist = " YOASOBI ".into();
        let shown = now_playing(&s, None).unwrap();
        assert_eq!(shown.title.as_deref(), Some("🎵 夜に駆ける — a very long title that goes on and on and on"));
        assert_eq!(shown.artist.as_deref(), Some("YOASOBI"));
    }
}
