//! Fake media sessions for tests (basic now playing, 9 December 2026): a
//! scripted session, a scripted picture, every call recorded. Tests never
//! read or control the real Windows media sessions.

use std::sync::Mutex;

use launcher_core::protocol::MediaRequest;

use crate::platform::{MediaChanged, MediaSessions, MediaSnapshot, PlaybackState, Timeline};

#[derive(Default)]
struct Inner {
    session: Option<MediaSnapshot>,
    thumbnail: Option<Vec<u8>>,
    changed: Option<MediaChanged>,
    controls: Vec<MediaRequest>,
    watches: usize,
    unwatches: usize,
    reads: usize,
    thumbnail_reads: usize,
    /// `current` fails with this sentence.
    read_fails: Option<String>,
}

#[derive(Default)]
pub struct FakeMediaSessions {
    inner: Mutex<Inner>,
    /// `watch` fails with this sentence (no events: the caller polls).
    pub no_events: Option<String>,
}

impl FakeMediaSessions {
    fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        let mut guard = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut guard)
    }

    /// What plays now; does not tell the watcher (see [`FakeMediaSessions::change`]).
    pub fn set(&self, session: Option<MediaSnapshot>, thumbnail: Option<Vec<u8>>) {
        self.with(|i| {
            i.session = session;
            i.thumbnail = thumbnail;
        });
    }

    /// What plays now, and Windows says so (the events a real session raises).
    pub fn change(&self, session: Option<MediaSnapshot>, thumbnail: Option<Vec<u8>>) {
        self.set(session, thumbnail);
        let changed = self.with(|i| i.changed.clone());
        if let Some(changed) = changed {
            changed();
        }
    }

    pub fn controls(&self) -> Vec<MediaRequest> {
        self.with(|i| i.controls.clone())
    }

    pub fn watching(&self) -> bool {
        self.with(|i| i.changed.is_some())
    }

    /// From now on `current` fails with `why` (`None`: it reads again).
    pub fn fail_reads(&self, why: Option<&str>) {
        self.with(|i| i.read_fails = why.map(str::to_owned));
    }

    /// (watch, unwatch, current, thumbnail) calls so far.
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        self.with(|i| (i.watches, i.unwatches, i.reads, i.thumbnail_reads))
    }
}

impl MediaSessions for FakeMediaSessions {
    fn watch(&self, changed: MediaChanged) -> Result<(), String> {
        self.with(|i| i.watches += 1);
        if let Some(why) = &self.no_events {
            return Err(why.clone());
        }
        self.with(|i| i.changed = Some(changed));
        Ok(())
    }

    fn unwatch(&self) {
        self.with(|i| {
            i.unwatches += 1;
            i.changed = None;
        });
    }

    fn current(&self) -> Result<Option<MediaSnapshot>, String> {
        self.with(|i| {
            i.reads += 1;
            match &i.read_fails {
                Some(why) => Err(why.clone()),
                None => Ok(i.session.clone()),
            }
        })
    }

    fn thumbnail(&self) -> Option<Vec<u8>> {
        self.with(|i| {
            i.thumbnail_reads += 1;
            i.thumbnail.clone()
        })
    }

    fn control(&self, request: MediaRequest) -> Result<(), String> {
        self.with(|i| i.controls.push(request));
        Ok(())
    }
}

impl FakeMediaSessions {
    /// A system that gives no events: `watch` fails with `why`.
    pub fn without_events(why: &str) -> FakeMediaSessions {
        FakeMediaSessions { no_events: Some(why.into()), ..FakeMediaSessions::default() }
    }
}

/// A sample song as a player gives it: 1 min 1.5 s into 3 min 35 s, said
/// at `at_unix_ms` (the offline link's card carries the same values).
pub fn sample_song(at_unix_ms: u64) -> MediaSnapshot {
    MediaSnapshot {
        source: "Spotify.exe".into(),
        title: "Stillwater Tides".into(),
        artist: "The Harbour Lights".into(),
        album: "Sample".into(),
        state: PlaybackState::Playing,
        can_play_pause: true,
        can_next: true,
        can_previous: true,
        can_seek: true,
        timeline: Some(Timeline { position_ms: 61_500, duration_ms: 215_000, at_unix_ms: Some(at_unix_ms) }),
    }
}
