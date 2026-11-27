/*******************************************************************************
 *  Index Runner - shared incremental media indexing
 *
 *  Used by both `whatson --index-only` (the whatson-index unit) and the
 *  server's background startup index. Incremental by default: only files not
 *  yet in the DB are ffprobed, and DB rows whose files vanished from disk are
 *  pruned — so a routine re-index touches directory listings, not media files
 *  (negligible drive activity). Rows under a path that could not be read, or
 *  under an empty source root, are kept: an unmounted volume is not a deleted
 *  library. `full` re-probes everything (e.g. after replacing files in place).
 ******************************************************************************/

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::core::config::AppConfig;
use crate::core::media::MediaItem;
use crate::core::types::{MediaId, MediaType};
use crate::indexer::database::MediaDatabase;
use crate::indexer::metadata::MetadataExtractor;
use crate::indexer::scanner::{DiscoveredFile, MediaScanner};

/// Unreadable paths named in the log per source; the rest are counted.
const UNREADABLE_LOG_CAP: usize = 5;

/// Outcome counts for an index run
#[derive(Debug, Default, Clone, Copy)]
pub struct IndexReport {
    /// Unique media files discovered on disk
    pub discovered: usize,
    /// Files probed this run (new files, or all when full)
    pub probed: usize,
    /// Probed files successfully stored
    pub stored: usize,
    /// Stale DB rows removed (file no longer on disk)
    pub pruned: usize,
    /// Rows absent from the scan but kept, because their source path could
    /// not be read or is an empty root
    pub kept: usize,
}

/// Scan every channel's media_sources (deduped), probe metadata, and update
/// the DB. Incremental unless `full`: already-indexed paths are skipped and
/// rows for vanished files are pruned.
pub async fn index_media(
    config: &AppConfig,
    db: &MediaDatabase,
    full: bool,
) -> crate::Result<IndexReport> {
    info!(
        "Starting media indexing ({})...",
        if full { "full re-probe" } else { "incremental" }
    );

    // 1. Gather the UNIQUE set of files across every channel's media_sources.
    // Multiple channels commonly share one source (e.g. /mnt/media1/shows), and
    // the same file can appear under overlapping sources — dedup both so each
    // file is considered exactly once.
    let mut seen_sources: HashSet<(PathBuf, bool, Vec<String>)> = HashSet::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut files: Vec<DiscoveredFile> = Vec::new();
    // Every channel's media_sources, plus its commercial pools (bumps need
    // indexed durations for schedule generation too).
    let mut sources: Vec<crate::core::media::MediaSource> = Vec::new();
    // Paths this run could not read, and roots it read as empty: rows under
    // them are not evidence of deleted files (#226).
    let mut unread: Vec<PathBuf> = Vec::new();
    let mut empty_roots: Vec<PathBuf> = Vec::new();
    for channel in &config.channels {
        sources.extend(channel.media_sources.iter().cloned());
        sources.extend(
            channel
                .commercial_config
                .pools
                .iter()
                .map(|p| crate::core::media::MediaSource::new(p.path.clone())),
        );
    }
    for source in &sources {
        let key = (
            source.path.clone(),
            source.recursive,
            source.patterns.clone(),
        );
        if !seen_sources.insert(key) {
            continue; // identical source already scanned
        }
        let scan = MediaScanner::scan_source(source);
        for (path, error) in scan.unreadable.iter().take(UNREADABLE_LOG_CAP) {
            warn!("Could not read {:?}: {}", path, error);
        }
        if scan.unreadable.len() > UNREADABLE_LOG_CAP {
            warn!(
                "...and {} more unreadable path(s) under {:?}",
                scan.unreadable.len() - UNREADABLE_LOG_CAP,
                scan.root
            );
        }
        unread.extend(scan.unreadable.into_iter().map(|(path, _)| path));
        if scan.root_empty {
            empty_roots.push(scan.root);
        }
        let before = files.len();
        for f in scan.files {
            if seen_files.insert(f.path.clone()) {
                files.push(f);
            }
        }
        info!(
            "Scanned {:?}: +{} new files",
            source.path,
            files.len() - before
        );
    }
    let mut report = IndexReport {
        discovered: files.len(),
        ..Default::default()
    };
    info!(
        "Discovered {} unique media file(s) across {} source(s)",
        report.discovered,
        seen_sources.len()
    );

    // 2. Incremental: skip already-indexed paths; prune rows for files that
    // vanished from disk (also covers sources removed from the config).
    let known: HashSet<String> = db.get_all_paths().await?.into_iter().collect();
    let on_disk: HashSet<String> = files
        .iter()
        .map(|f| f.path.to_string_lossy().to_string())
        .collect();
    // An empty root that has indexed rows under it reads as an unmounted
    // volume, not as a library someone deleted.
    for root in empty_roots {
        if known.iter().any(|p| Path::new(p).starts_with(&root)) {
            warn!(
                "Source root {:?} is empty but the index has rows under it (unmounted volume?)",
                root
            );
            unread.push(root);
        }
    }
    let (kept, stale): (Vec<String>, Vec<String>) = known
        .difference(&on_disk)
        .cloned()
        .partition(|p| unread.iter().any(|u| Path::new(p).starts_with(u)));
    if !kept.is_empty() {
        report.kept = kept.len();
        warn!(
            "Kept {} indexed item(s) under {} path(s) that could not be read or are empty",
            kept.len(),
            unread.len()
        );
    }
    if !stale.is_empty() {
        report.pruned = db.delete_paths(&stale).await? as usize;
        info!("Pruned {} stale item(s) no longer on disk", report.pruned);
    }
    if !full {
        files.retain(|f| !known.contains(f.path.to_string_lossy().as_ref()));
    }
    report.probed = files.len();
    if files.is_empty() {
        info!("Index up to date — nothing to probe.");
        return Ok(report);
    }

    // 3. Probe metadata concurrently. ffprobe is a blocking subprocess, so each
    // probe runs on the blocking pool; a semaphore bounds how many run at once.
    let concurrency = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 16);
    info!(
        "Probing {} file(s) with {} concurrent workers...",
        report.probed, concurrency
    );
    let sem = Arc::new(Semaphore::new(concurrency));
    let mut set: JoinSet<bool> = JoinSet::new();
    for file in files {
        let permit = sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| crate::WhatsOnError::Scheduling(format!("semaphore closed: {}", e)))?;
        let db = db.clone();
        set.spawn(async move {
            let _permit = permit; // released on task completion
            let path = file.path.clone();
            let probe = tokio::task::spawn_blocking(move || {
                MetadataExtractor::extract_metadata_sync(&path)
            })
            .await;
            match probe {
                Ok(Ok((duration, metadata))) => {
                    let media_type =
                        MediaScanner::get_media_type(&file.path).unwrap_or(MediaType::Video);
                    let mut item = MediaItem::new(
                        MediaId::generate(),
                        file.path.clone(),
                        duration,
                        media_type,
                    );
                    item.metadata = metadata;
                    if let Err(e) = db.upsert_media(&item).await {
                        warn!("Failed to store {:?}: {}", file.path, e);
                        return false;
                    }
                    true
                }
                Ok(Err(e)) => {
                    warn!("Failed to extract metadata for {:?}: {}", file.path, e);
                    false
                }
                Err(e) => {
                    warn!("Probe task panicked for {:?}: {}", file.path, e);
                    false
                }
            }
        });
    }

    let total = report.probed;
    let mut done = 0usize;
    while let Some(res) = set.join_next().await {
        done += 1;
        if matches!(res, Ok(true)) {
            report.stored += 1;
        }
        if done.is_multiple_of(500) {
            info!("  indexed {}/{}...", done, total);
        }
    }
    info!(
        "Indexing complete: {} probed, {} stored, {} pruned.",
        report.probed, report.stored, report.pruned
    );

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::channel::{Channel, MarathonOrder, ScheduleTemplate};
    use crate::core::media::MediaSource;
    use crate::core::types::ChannelId;

    fn config_for(roots: &[&Path]) -> AppConfig {
        let mut channel = Channel::new(
            ChannelId("some-channel".to_string()),
            "Some Channel".to_string(),
            ScheduleTemplate::Marathon {
                block_duration: None,
                order: MarathonOrder::Listed,
            },
        );
        channel.media_sources = roots
            .iter()
            .map(|r| MediaSource::new(r.to_path_buf()))
            .collect();
        AppConfig {
            app: Default::default(),
            channels: vec![channel],
            media_paths: Vec::new(),
        }
    }

    async fn db_with(paths: &[PathBuf]) -> MediaDatabase {
        let db = MediaDatabase::new_in_memory().await.unwrap();
        for (n, path) in paths.iter().enumerate() {
            let item = MediaItem::new(
                MediaId::new(format!("item-{n}")),
                path.clone(),
                chrono::Duration::seconds(600),
                MediaType::Video,
            );
            db.upsert_media(&item).await.unwrap();
        }
        db
    }

    #[tokio::test]
    async fn test_missing_root_keeps_its_rows() {
        // #226: a root that is not there says nothing about its files.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("some-show");
        let db = db_with(&[root.join("Some Show - S01E01.mkv")]).await;

        let report = index_media(&config_for(&[&root]), &db, false)
            .await
            .unwrap();

        assert_eq!((report.pruned, report.kept), (0, 1));
        assert_eq!(db.get_all_paths().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_empty_root_keeps_its_rows() {
        // #226: an unmounted mount point is an empty directory.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("some-show");
        std::fs::create_dir_all(&root).unwrap();
        let db = db_with(&[root.join("Some Show - S01E01.mkv")]).await;

        let report = index_media(&config_for(&[&root]), &db, false)
            .await
            .unwrap();

        assert_eq!((report.pruned, report.kept), (0, 1));
        assert_eq!(db.get_all_paths().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_readable_root_prunes_vanished_files() {
        // A root that was read and holds other entries: a missing file is
        // gone, and its row goes too.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("some-show");
        std::fs::create_dir_all(root.join("Season 02")).unwrap();
        let db = db_with(&[root.join("Some Show - S01E01.mkv")]).await;

        let report = index_media(&config_for(&[&root]), &db, false)
            .await
            .unwrap();

        assert_eq!((report.pruned, report.kept), (1, 0));
        assert!(db.get_all_paths().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_missing_root_does_not_shield_another_root() {
        // Protection is per path: rows under a readable root still prune
        // while a second root is missing.
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("show-sequel");
        let present = tmp.path().join("some-show");
        std::fs::create_dir_all(present.join("Season 02")).unwrap();
        let db = db_with(&[
            gone.join("Show Sequel - S01E01.mkv"),
            present.join("Some Show - S01E01.mkv"),
        ])
        .await;

        let report = index_media(&config_for(&[&gone, &present]), &db, false)
            .await
            .unwrap();

        assert_eq!((report.pruned, report.kept), (1, 1));
        let left = db.get_all_paths().await.unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].contains("show-sequel"));
    }

    #[tokio::test]
    async fn test_rows_outside_every_source_still_prune() {
        // A source removed from the config: its rows are under no scanned
        // root, so nothing protects them.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("some-show");
        std::fs::create_dir_all(root.join("Season 02")).unwrap();
        let db = db_with(&[tmp.path().join("old-source").join("Old - S01E01.mkv")]).await;

        let report = index_media(&config_for(&[&root]), &db, false)
            .await
            .unwrap();

        assert_eq!((report.pruned, report.kept), (1, 0));
    }
}
