/*******************************************************************************
 *  Browse API - server-side media directory browser for the queue picker
 *
 *  Lets the web UI navigate the server's configured media roots (channel
 *  media_sources + global media_paths), see folders and playable media files,
 *  and enqueue them by path — including media that is not in the indexed DB
 *  (e.g. a movies directory that no channel schedules).
 *
 *  Security: every requested path is canonicalized (resolving `..` and
 *  symlinks) and rejected unless it lands inside a configured root, so the API
 *  cannot be used to read arbitrary server files.
 ******************************************************************************/

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::indexer::scanner::MediaScanner;
use crate::web::AppState;

#[derive(Debug, Deserialize)]
pub struct BrowseParams {
    /// Directory to list. Absent → list the configured roots themselves.
    pub path: Option<String>,
}

#[derive(Serialize)]
pub struct BrowseEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    /// A playable media file (known video/audio extension).
    pub is_media: bool,
    pub size_bytes: Option<u64>,
    /// Last-modified time, seconds since the Unix epoch (files only).
    pub mtime: Option<u64>,
}

#[derive(Serialize)]
pub struct BrowseResponse {
    /// The directory being listed (None when listing the roots).
    pub path: Option<String>,
    /// Parent directory, if navigating up stays within a root.
    pub parent: Option<String>,
    /// Configured top-level roots (for the root selector).
    pub roots: Vec<String>,
    pub entries: Vec<BrowseEntry>,
}

/// The set of top-level directories the UI may browse: every channel
/// media_source path plus the global media_paths, canonicalized and deduped,
/// with any root that is nested inside another dropped (keep the topmost).
pub fn browse_roots(state: &AppState) -> Vec<PathBuf> {
    let mut raw: Vec<PathBuf> = Vec::new();
    for ch in &state.config.channels {
        for s in &ch.media_sources {
            raw.push(s.path.clone());
        }
    }
    raw.extend(state.config.media_paths.iter().cloned());

    // Canonicalize, keep existing dirs, dedup.
    let mut seen = HashSet::new();
    let mut canon: Vec<PathBuf> = Vec::new();
    for r in raw {
        if let Ok(c) = r.canonicalize() {
            if c.is_dir() && seen.insert(c.clone()) {
                canon.push(c);
            }
        }
    }
    // Drop roots nested under another root (keep topmost entry points only).
    let mut roots: Vec<PathBuf> = canon
        .iter()
        .filter(|r| !canon.iter().any(|o| *o != **r && r.starts_with(o)))
        .cloned()
        .collect();
    roots.sort();
    roots
}

/// True if `path` is inside one of the allowed roots.
pub fn under_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| path.starts_with(r))
}

/// GET /api/browse — list a directory (or the roots) for the queue file picker.
pub async fn browse(
    State(state): State<AppState>,
    Query(params): Query<BrowseParams>,
) -> Result<Json<BrowseResponse>, StatusCode> {
    let roots = browse_roots(&state);
    let roots_str: Vec<String> = roots.iter().map(|r| r.to_string_lossy().into()).collect();

    // No path → present the roots themselves as the top level.
    let Some(req_path) = params.path.filter(|p| !p.is_empty()) else {
        let entries = roots
            .iter()
            .map(|r| BrowseEntry {
                name: r.to_string_lossy().into(),
                path: r.to_string_lossy().into(),
                is_dir: true,
                is_media: false,
                size_bytes: None,
                mtime: std::fs::metadata(r)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs()),
            })
            .collect();
        return Ok(Json(BrowseResponse {
            path: None,
            parent: None,
            roots: roots_str,
            entries,
        }));
    };

    // Canonicalize + confine to a root.
    let canon = PathBuf::from(&req_path)
        .canonicalize()
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if !under_root(&canon, &roots) || !canon.is_dir() {
        return Err(StatusCode::FORBIDDEN);
    }

    let mut dirs: Vec<BrowseEntry> = Vec::new();
    let mut media: Vec<BrowseEntry> = Vec::new();
    let read = std::fs::read_dir(&canon).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    for entry in read.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue; // hide dotfiles
        }
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };
        if ft.is_dir() {
            // Dir mtime = last direct-children change (file added/removed at
            // this level). Not recursive — a subtree walk per listing is too
            // costly — but it makes "Newest first" meaningful level by level,
            // which is where new media actually appears in a dir-shaped
            // library.
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            dirs.push(BrowseEntry {
                name,
                path: p.to_string_lossy().into(),
                is_dir: true,
                is_media: false,
                size_bytes: None,
                mtime,
            });
        } else if ft.is_file() && MediaScanner::get_media_type(&p).is_some() {
            let meta = entry.metadata().ok();
            let size = meta.as_ref().map(|m| m.len());
            let mtime = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            media.push(BrowseEntry {
                name,
                path: p.to_string_lossy().into(),
                is_dir: false,
                is_media: true,
                size_bytes: size,
                mtime,
            });
        }
    }
    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    media.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    let mut entries = dirs;
    entries.extend(media);

    // Parent, but never above a root.
    let parent = canon
        .parent()
        .filter(|p| under_root(p, &roots))
        .map(|p| p.to_string_lossy().to_string());

    Ok(Json(BrowseResponse {
        path: Some(canon.to_string_lossy().into()),
        parent,
        roots: roots_str,
        entries,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_root_confines_to_roots() {
        let roots = vec![
            PathBuf::from("/mnt/media1/shows"),
            PathBuf::from("/mnt/media2/movies"),
        ];
        // inside a root (and the root itself)
        assert!(under_root(Path::new("/mnt/media1/shows"), &roots));
        assert!(under_root(
            Path::new("/mnt/media1/shows/Cowboy Bebop/ep1.mkv"),
            &roots
        ));
        assert!(under_root(Path::new("/mnt/media2/movies/a.mkv"), &roots));
        // outside every root — must be rejected
        assert!(!under_root(Path::new("/etc/passwd"), &roots));
        assert!(!under_root(Path::new("/mnt/media1"), &roots));
        assert!(!under_root(Path::new("/mnt/media1/other"), &roots));
        // a sibling that merely shares a name prefix is NOT under the root
        assert!(!under_root(Path::new("/mnt/media1/shows-secret/x"), &roots));
    }
}
