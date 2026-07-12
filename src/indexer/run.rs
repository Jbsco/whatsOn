/*******************************************************************************
 *  Index Runner - shared incremental media indexing
 *
 *  Used by both `whatson --index-only` (the whatson-index unit) and the
 *  server's background startup index. Incremental by default: only files not
 *  yet in the DB are ffprobed, and DB rows whose files vanished from disk are
 *  pruned — so a routine re-index touches directory listings, not media files
 *  (negligible drive activity). `full` re-probes everything (e.g. after
 *  replacing files in place).
 ******************************************************************************/

use std::collections::HashSet;
use std::path::PathBuf;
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
        match MediaScanner::scan_source(source) {
            Ok(scanned) => {
                let before = files.len();
                for f in scanned {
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
            Err(e) => warn!("Failed to scan {:?}: {}", source.path, e),
        }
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
    let stale: Vec<String> = known.difference(&on_disk).cloned().collect();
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
