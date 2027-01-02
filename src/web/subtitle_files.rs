/*******************************************************************************
 *  Subtitle files - one text subtitle track as a small file of its own (#353)
 *
 *  ffmpeg's subtitles filter reads its whole input before the first picture,
 *  which takes minutes for a large video. Here a track and the fonts beside
 *  it are copied once into a small Matroska file, and streams burn in from
 *  that. A task makes these files before programs start.
 ******************************************************************************/

use chrono::{DateTime, Utc};
use futures::future::{BoxFuture, FutureExt, Shared};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::process::Command;
use tracing::{debug, info, warn};

use super::streaming::{self, ProbeStream};
use super::{matroska_subtitles, subtitle_choice};
use crate::schedule_engine::generator::ScheduleBlock;
use crate::shared_state::SharedAppState;

/// Room for made files. The ones used longest ago go first.
const KEEP_BYTES: u64 = 1024 * 1024 * 1024;

/// A file used this recently stays, even past `KEEP_BYTES`: a stream may be
/// about to open it.
const IN_USE: Duration = Duration::from_secs(10 * 60);

/// How often the task looks at what plays now and next. Each program is
/// probed once.
const LOOK_EVERY: Duration = Duration::from_secs(15);

/// Programs per channel made ahead: the one on now and the one after it.
const PROGRAMS_AHEAD: usize = 2;

type Work = Shared<BoxFuture<'static, bool>>;

/// One text subtitle track of a video.
#[derive(Clone, Debug)]
struct Track {
    video: PathBuf,
    /// Absolute stream index, for ffmpeg.
    index: usize,
    /// Place among the video's subtitle tracks.
    nth: usize,
    codec: String,
    lines: Option<u64>,
}

pub struct SubtitleFiles {
    /// None when the database has no folder to be beside.
    dir: Option<PathBuf>,
    /// Files being made now, so that every stream waits for the same one.
    in_work: Mutex<HashMap<PathBuf, Work>>,
    /// Files that could not be made, so that no video is read again for it.
    failed: Mutex<HashSet<PathBuf>>,
}

impl SubtitleFiles {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            in_work: Mutex::default(),
            failed: Mutex::default(),
        }
    }

    /// The file for text subtitle track `index` of `video`, made now if it is
    /// not there yet. None when it cannot be made.
    pub(super) async fn get(
        self: &Arc<Self>,
        video: &Path,
        streams: &[ProbeStream],
        index: usize,
    ) -> Option<PathBuf> {
        let stream = streams.iter().find(|s| s.index == index)?;
        let track = Track {
            video: video.to_path_buf(),
            index,
            nth: streaming::subtitle_relative_index(streams, index),
            codec: stream.codec_name.clone()?,
            lines: subtitle_choice::line_count(stream),
        };
        let file = self.dir.as_ref()?.join(name_for(video, index)?);
        if file.is_file() {
            // Its time says when it was last used, for `make_room`.
            let _ = std::fs::File::open(&file).and_then(|f| f.set_modified(SystemTime::now()));
            return Some(file);
        }
        if self.failed.lock().unwrap().contains(&file) {
            return None;
        }
        let work = self
            .in_work
            .lock()
            .unwrap()
            .entry(file.clone())
            .or_insert_with(|| {
                // A task of its own: it goes on when the viewer who asked
                // for it leaves, so a reload finds it done.
                let files = self.clone();
                let file = file.clone();
                let task = tokio::spawn(async move {
                    let made = files.make(&track, &file).await;
                    if !made {
                        files.failed.lock().unwrap().insert(file.clone());
                    }
                    files.in_work.lock().unwrap().remove(&file);
                    made
                });
                task.map(|made| made.unwrap_or(false)).boxed().shared()
            })
            .clone();
        work.await.then_some(file)
    }

    async fn make(&self, track: &Track, file: &Path) -> bool {
        let started = Instant::now();
        let part = file.with_extension("part");
        let made = match make_part(track, &part).await {
            Ok(how) => tokio::fs::rename(&part, file)
                .await
                .map(|()| how)
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        let name = track
            .video
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        match made {
            Ok(how) => {
                info!(
                    "Subtitle track {} of '{}' copied {} in {:.1}s",
                    track.index,
                    name,
                    how,
                    started.elapsed().as_secs_f64()
                );
                if let Some(dir) = &self.dir {
                    make_room(dir, KEEP_BYTES, SystemTime::now());
                }
                true
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&part).await;
                warn!(
                    "Subtitle track {} of '{}' stays in its video: {}",
                    track.index, name, e
                );
                false
            }
        }
    }

    /// Drop what an earlier run left half made.
    fn sweep(&self) {
        let Some(entries) = self.dir.as_ref().and_then(|d| std::fs::read_dir(d).ok()) else {
            return;
        };
        for path in entries.flatten().map(|e| e.path()) {
            if path.extension().is_some_and(|e| e == "part") {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// File name for a track of a video as it is now: a changed video gets
/// another one.
fn name_for(video: &Path, index: usize) -> Option<String> {
    let meta = std::fs::metadata(video).ok()?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (video, meta.len(), meta.modified().ok(), index).hash(&mut hash);
    Some(format!("{:016x}.mkv", hash.finish()))
}

/// Write a track to `part`, through the video's own index where it has a
/// complete one, else by a read of the whole video. Says which it was.
async fn make_part(track: &Track, part: &Path) -> Result<&'static str, String> {
    if let Some(dir) = part.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| e.to_string())?;
    }
    if let Some(lines) = track.lines {
        let (video, nth, to) = (track.video.clone(), track.nth, part.to_path_buf());
        let indexed = tokio::task::spawn_blocking(move || {
            let mut out = std::io::BufWriter::new(std::fs::File::create(to)?);
            let from = std::fs::File::open(video)?;
            let done = matroska_subtitles::copy_track(from, nth, lines, &mut out)?;
            out.flush()?;
            Ok::<bool, std::io::Error>(done)
        })
        .await
        .map_err(|e| e.to_string())?;
        match indexed {
            Ok(true) => return Ok("through its index"),
            Ok(false) => {}
            Err(e) => debug!("index of {} not used: {}", track.video.display(), e),
        }
    }
    let out = Command::new("ffmpeg")
        .args(whole_read_args(track, part))
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(said.lines().last().unwrap_or("ffmpeg failed").to_string());
    }
    Ok("by a whole read")
}

/// Lines keep the times that they have in the video (`-copyts`), which the
/// stream's filter chain counts on.
fn whole_read_args(track: &Track, part: &Path) -> Vec<std::ffi::OsString> {
    let codec = match track.codec.as_str() {
        "ass" | "subrip" => "copy",
        _ => "ass",
    };
    let map = format!("0:{}", track.index);
    let mut args: Vec<std::ffi::OsString> = ["-nostdin", "-v", "error", "-y", "-copyts", "-i"]
        .iter()
        .map(Into::into)
        .collect();
    args.push(track.video.clone().into());
    args.extend(
        ["-map", &map, "-map", "0:t?", "-c", "copy", "-c:s", codec]
            .iter()
            .map(Into::into),
    );
    args.extend(["-f", "matroska"].iter().map(Into::into));
    args.push(part.into());
    args
}

/// Remove the files used longest ago until `keep` bytes are left.
fn make_room(dir: &Path, keep: u64, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "mkv"))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), e.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (used, size, path) in files {
        let idle = now.duration_since(used).unwrap_or_default();
        if total <= keep || idle < IN_USE {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

/// Videos that a channel plays at `now` and next, with their start times.
fn programs_ahead(
    blocks: &[ScheduleBlock],
    now: DateTime<Utc>,
) -> impl Iterator<Item = (DateTime<Utc>, PathBuf)> + '_ {
    blocks
        .iter()
        .filter(move |b| now < b.end_time)
        .take(PROGRAMS_AHEAD)
        .map(|b| (b.start_time, b.primary_media.path.clone()))
}

/// Start the task that makes subtitle files before programs start, for every
/// channel with a subtitle language.
pub fn spawn(state: SharedAppState) {
    tokio::spawn(async move {
        state.subtitle_files.sweep();
        let mut seen: HashSet<(String, PathBuf)> = HashSet::new();
        loop {
            let now = Utc::now();
            let mut programs = Vec::new();
            {
                let schedules = state.schedule_cache.read().await;
                for channel in &state.config.channels {
                    if let (Some(_), Some((_, blocks))) =
                        (&channel.subtitle_language, schedules.get(&channel.id.0))
                    {
                        programs.extend(
                            programs_ahead(blocks, now)
                                .map(|(start, video)| (start, video, channel)),
                        );
                    }
                }
            }
            programs.sort_by_key(|(start, _, _)| *start);
            let mut looked_at = HashSet::new();
            for (_, video, channel) in &programs {
                let key = (channel.id.0.clone(), video.clone());
                if !seen.contains(&key) {
                    let streams = streaming::probe_streams(video).await;
                    let (_, subtitle) = streaming::channel_tracks(
                        &streams,
                        channel.audio_language.as_deref(),
                        channel.subtitle_language.as_deref(),
                    );
                    if let Some((index, codec)) = subtitle {
                        if !streaming::is_bitmap_subtitle(&codec) {
                            state.subtitle_files.get(video, &streams, index).await;
                        }
                    }
                }
                looked_at.insert(key);
            }
            seen = looked_at;
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("whatson-test-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, size: usize, idle: Duration) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, vec![0; size]).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::now() - idle)
                .unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn changed_video_gets_another_file() {
        let folder = Folder::new();
        let video = folder.file("Some Show - 01.mkv", 10, Duration::ZERO);
        let first = name_for(&video, 2).unwrap();
        assert_eq!(name_for(&video, 2).unwrap(), first);
        assert_ne!(name_for(&video, 3).unwrap(), first, "another track");
        folder.file("Some Show - 01.mkv", 11, Duration::ZERO);
        assert_ne!(name_for(&video, 2).unwrap(), first, "another size");
        assert_eq!(name_for(&folder.0.join("gone.mkv"), 2), None);
    }

    #[test]
    fn oldest_files_make_room() {
        let folder = Folder::new();
        let hour = Duration::from_secs(3600);
        let oldest = folder.file("a.mkv", 100, 3 * hour);
        let older = folder.file("b.mkv", 100, 2 * hour);
        let in_use = folder.file("c.mkv", 100, Duration::from_secs(5));
        let being_made = folder.file("d.part", 1000, 4 * hour);

        make_room(&folder.0, 300, SystemTime::now());
        assert!(oldest.exists(), "all of it fits");

        make_room(&folder.0, 200, SystemTime::now());
        assert!(!oldest.exists());
        assert!(older.exists());

        make_room(&folder.0, 0, SystemTime::now());
        assert!(!older.exists());
        assert!(in_use.exists(), "a stream may be about to open it");
        assert!(being_made.exists());
    }

    #[tokio::test]
    async fn video_that_gives_no_track_is_tried_once() {
        let folder = Folder::new();
        let video = folder.file("Some Show - 01.mkv", 10, Duration::ZERO);
        let made = folder.0.join("subtitles");
        let files = Arc::new(SubtitleFiles::new(Some(made.clone())));
        let streams: Vec<ProbeStream> = serde_json::from_str(
            r#"[{"index": 0, "codec_type": "subtitle", "codec_name": "ass"}]"#,
        )
        .unwrap();

        assert_eq!(files.get(&video, &streams, 0).await, None);
        assert_eq!(files.failed.lock().unwrap().len(), 1);
        assert!(files.in_work.lock().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(&made).unwrap().count(), 0, "no remains");
        assert_eq!(files.get(&video, &streams, 0).await, None);

        let nowhere = Arc::new(SubtitleFiles::new(None));
        assert_eq!(nowhere.get(&video, &streams, 0).await, None);
    }

    #[test]
    fn formats_matroska_has_no_place_for_become_ass() {
        let track = |codec: &str| Track {
            video: PathBuf::from("/media/some-show.mp4"),
            index: 3,
            nth: 0,
            codec: codec.to_string(),
            lines: None,
        };
        let codec_of = |codec: &str| {
            let args = whole_read_args(&track(codec), Path::new("/out.part"));
            let at = args.iter().position(|a| a == "-c:s").unwrap();
            args[at + 1].clone()
        };
        assert_eq!(codec_of("ass"), "copy");
        assert_eq!(codec_of("subrip"), "copy");
        assert_eq!(codec_of("mov_text"), "ass");
    }
}
