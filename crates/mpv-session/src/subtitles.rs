//! External tracks belong to one engine. Network-backed sub-add may
//! block, so attach serially off the UI thread after demux starts.
use super::{Session, TrackKind, meta};
use std::sync::mpsc;
use std::collections::HashSet;
use mpv_engine::Engine;

// mpv normally appends exactly one external subtitle per successful
// sub-add. Read only that row. Unusual track reordering, removal or a
// multi-stream file falls back to comparing subtitle IDs.
fn subtitle_ids(engine: &Engine) -> (i64, Vec<(i64, bool)>) {
    let mut ids = Vec::new();
    let mut count = 0;
    for i in 0..4096 {
        let base = format!("track-list/{i}");
        let Ok(id) = engine.get_property::<i64>(&format!("{base}/id")) else { break };
        count += 1;
        if engine.get_property::<String>(&format!("{base}/type")).ok().as_deref() == Some("sub") {
            ids.push((id, engine.get_property::<bool>(&format!("{base}/external")).unwrap_or(false)));
        }
    }
    (count, ids)
}

fn added_subtitle(engine: &Engine, count: &mut i64, known: &mut HashSet<i64>) -> Option<i64> {
    let base = format!("track-list/{count}");
    if engine.get_property::<i64>(&format!("track-list/{}/id", *count + 1)).is_err()
        && engine.get_property::<String>(&format!("{base}/type")).ok().as_deref() == Some("sub")
        && engine.get_property::<bool>(&format!("{base}/external")).unwrap_or(false)
    {
        if let Ok(id) = engine.get_property::<i64>(&format!("{base}/id")) {
            if known.insert(id) {
                *count += 1;
                return Some(id);
            }
        }
    }
    let (size, ids) = subtitle_ids(engine);
    let added = ids.iter().find(|(id, external)| *external && !known.contains(id)).map(|t| t.0);
    *count = size;
    *known = ids.into_iter().map(|t| t.0).collect();
    added
}


/// A caller's stable stream index and the metadata to show in mpv.
/// The URL can contain private query parameters. Do not log it.
#[derive(Clone)]
pub struct ExternalSubtitle {
    pub index: i64,
    pub url: String,
    pub title: String,
    pub language: String,
}

#[derive(Default)]
pub(super) struct Subtitles {
    pub(super) tracks: Vec<ExternalSubtitle>,
    pub(super) preferred: Option<i64>,
    results: Option<mpsc::Receiver<(i64, i64)>>,
    ids: Vec<(i64, i64)>,
    started: usize,
    reloaded: Vec<i64>,
    deferred: Vec<i64>,
    reload: Option<Reload>,
    failed_reload: Option<i64>,
    lifetime: std::sync::Arc<()>,
}

struct Reload {
    id: i64,
    index: i64,
    worker: std::thread::JoinHandle<Option<i64>>,
}

fn run_reload(engine: &mpv_engine::Engine, id: i64) -> Option<i64> {
    engine.command("sub-reload", &[&id.to_string()]).ok()?;
    // mpv may replace a non-final external track with a new ID.
    Some(engine.get_property::<i64>("sid").unwrap_or(id))
}

impl Session {
    pub fn attach_subtitles(&mut self, tracks: Vec<ExternalSubtitle>, preferred: Option<i64>) {
        self.finish_reload();
        self.1 = Subtitles {
            tracks,
            preferred,
            ..Default::default()
        };
    }

    pub fn external_subtitle_ids(&self) -> &[(i64, i64)] {
        &self.1.ids
    }

    /// Queue another local track without reattaching the existing ones. A later
    /// manual pick clears the pending automatic selection.
    pub fn append_subtitle(&mut self, track: ExternalSubtitle) {
        self.1.preferred = Some(track.index);
        self.1.tracks.push(track);
    }

    /// Called only after the external track worker has drained.
    pub fn remove_local_subtitle(&mut self, index: i64) {
        if self.subtitles_pending() {
            return;
        }
        if let Some(&(id, _)) = self.1.ids.iter().find(|(_, i)| *i == index) {
            let engine = match &self.0 {
                super::Backend::Exported(s) => &s.engine,
                super::Backend::Sw(s) => &s.engine,
            };
            let _ = engine.command("sub-remove", &[&id.to_string()]);
        }
        self.1.ids.retain(|(_, i)| *i != index);
        self.1.tracks.retain(|t| t.index != index);
        self.1.started = self.1.tracks.len();
        self.1.deferred.retain(|i| *i != index);
        self.1.reloaded.retain(|i| *i != index);
        if self.1.preferred == Some(index) {
            self.1.preferred = None;
        }
    }

    /// Refresh an already attached local SRT after an atomic replacement.
    pub fn reload_local_subtitle(&mut self, index: i64) -> bool {
        self.finish_reload();
        let Some(&(id, _)) = self.1.ids.iter().find(|(_, i)| *i == index) else {
            return false;
        };
        // mpv selects the track on sub-reload, even with subtitles off.
        // Coalesce inactive updates until the viewer returns to this track.
        if self.current_track_ids().1 != Some(id) {
            if !self.1.deferred.contains(&index) {
                self.1.deferred.push(index);
            }
            return true;
        }
        self.reload_attached(id, index)
    }

    /// Submit a replacement without blocking playback. Wait for
    /// subtitles_pending() to clear before replacing the same file again.
    /// A manual selection takes precedence over an outstanding reload.
    pub fn queue_local_subtitle_reload(&mut self, index: i64) -> bool {
        if self.subtitles_pending() { return false; }
        let Some(&(id, _)) = self.1.ids.iter().find(|(_, i)| *i == index) else {
            return false;
        };
        if self.current_track_ids().1 != Some(id) {
            return self.reload_local_subtitle(index);
        }
        let engine = match &self.0 {
            super::Backend::Exported(s) => s.engine.clone(),
            super::Backend::Sw(s) => s.engine.clone(),
        };
        let Ok(worker) = std::thread::Builder::new().name("mpv-sub-reload".into())
            .spawn(move || run_reload(&engine, id)) else {
            return self.reload_attached(id, index);
        };
        self.1.reload = Some(Reload { id, index, worker });
        true
    }

    /// Consume a failed reload for this caller's stable stream index.
    pub fn take_subtitle_reload_error(&mut self, index: i64) -> bool {
        self.1.failed_reload.take_if(|i| *i == index).is_some()
    }

    // Explicit track edits and source replacement serialize with the
    // in-flight mpv command. Normal poll only joins a finished worker.
    pub(super) fn finish_reload(&mut self) -> Option<(i64, i64)> {
        let Reload { id, index, worker } = self.1.reload.take()?;
        let Some(sid) = worker.join().ok().flatten() else {
            self.1.failed_reload = Some(index);
            return None;
        };
        self.note_reload(id, index, sid);
        Some((id, self.1.ids.iter().find(|t| t.1 == index)?.0))
    }

    pub(super) fn refresh_deferred(&mut self, id: i64) -> i64 {
        if let Some(&(_, index)) = self.1.ids.iter().find(|(sid, _)| *sid == id) {
            if self.1.deferred.contains(&index) {
                if self.reload_attached(id, index) {
                    return self.1.ids.iter().find(|(_, i)| *i == index).map_or(id, |t| t.0);
                }
            }
        }
        id
    }

    fn reload_attached(&mut self, id: i64, index: i64) -> bool {
        let engine = match &self.0 {
            super::Backend::Exported(s) => &s.engine,
            super::Backend::Sw(s) => &s.engine,
        };
        let Some(sid) = run_reload(engine, id) else { return false };
        self.note_reload(id, index, sid);
        true
    }

    fn note_reload(&mut self, id: i64, index: i64, sid: i64) {
        if sid != id && !self.1.ids.iter().any(|t| t.0 == sid) {
            if let Some(pair) = self.1.ids.iter_mut().find(|t| t.1 == index) {
                pair.0 = sid;
            }
        }
        if !self.1.reloaded.contains(&index) {
            self.1.reloaded.push(index);
        }
        self.1.deferred.retain(|i| *i != index);
    }

    // mpv discards the sub-add title and language on sub-reload.
    pub(super) fn restore_reloaded_metadata(&self, tracks: &mut [meta::Track]) {
        for &index in &self.1.reloaded {
            let Some(&(id, _)) = self.1.ids.iter().find(|(_, i)| *i == index) else {
                continue;
            };
            let Some(source) = self.1.tracks.iter().find(|s| s.index == index) else {
                continue;
            };
            if let Some(track) = tracks
                .iter_mut()
                .find(|t| t.ty == TrackKind::Sub && t.id == id)
            {
                track.title.clone_from(&source.title);
                track.lang.clone_from(&source.language);
            }
        }
    }

    pub fn subtitles_pending(&self) -> bool {
        self.1.reload.is_some() || self.1.started < self.1.tracks.len() || self.1.results.is_some()
    }

    pub(super) fn poll_subtitles(&mut self) {
        if let Some(job) = &self.1.reload {
            if !job.worker.is_finished() { return; }
            self.finish_reload();
        }
        if self.1.tracks.is_empty() {
            return;
        }
        if self.1.results.is_none()
            && self.1.started < self.1.tracks.len()
            && self.position().is_some()
        {
            let tracks = self.1.tracks[self.1.started..].to_vec();
            self.1.started = self.1.tracks.len();
            let engine = match &self.0 {
                super::Backend::Exported(s) => s.engine.clone(),
                super::Backend::Sw(s) => s.engine.clone(),
            };
            let (tx, rx) = mpsc::channel();
            self.1.results = Some(rx);
            let lifetime = std::sync::Arc::downgrade(&self.1.lifetime);
            let _ = std::thread::Builder::new()
                .name("mpv-subtitles".into())
                .spawn(move || {
                    let (mut count, ids) = subtitle_ids(&engine);
                    let mut known = ids.into_iter().map(|t| t.0).collect();
                    for track in tracks {
                        if lifetime.upgrade().is_none() {
                            break;
                        }
                        if engine
                            .command(
                                "sub-add",
                                &[&track.url, "auto", &track.title, &track.language],
                            )
                            .is_err()
                        {
                            continue;
                        }
                        if let Some(id) = added_subtitle(&engine, &mut count, &mut known) {
                            if tx.send((id, track.index)).is_err() {
                                break;
                            }
                        }
                    }
                });
        }
        while let Some(rx) = &self.1.results {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.1.results = None;
                    break;
                }
            };
            self.1.ids.push(result);
            if self.1.preferred == Some(result.1) {
                self.set_subtitle_track(Some(result.0));
            }
        }
    }
}
