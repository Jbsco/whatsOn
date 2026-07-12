/*******************************************************************************
 *  Scanner - Filesystem traversal and media discovery
 ******************************************************************************/

use crate::core::media::MediaSource;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Discovered media file
#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub path: PathBuf,
    pub relative_to: PathBuf,
}

/// Media scanner for filesystem traversal
pub struct MediaScanner;

impl MediaScanner {
    /// Scan a media source and return all matching files.
    /// If the source path is a file (not a directory), return it directly.
    pub fn scan_source(source: &MediaSource) -> crate::Result<Vec<DiscoveredFile>> {
        let mut files = Vec::new();

        // Playlist sources (.mpcpl/.m3u/.m3u8): the media = the files the
        // playlist lists, matched by basename within the playlist's own
        // directory tree (MPC playlists carry authoring-machine paths).
        if source.is_playlist() {
            let names = source.playlist_basenames();
            let root = source
                .path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| source.path.clone());
            for entry in WalkDir::new(&root)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if entry.file_type().is_file() {
                    let path = entry.path();
                    let named = path
                        .file_name()
                        .map(|f| names.contains(&f.to_string_lossy().to_lowercase()))
                        .unwrap_or(false);
                    if named && Self::matches_patterns(path, &source.patterns) {
                        files.push(DiscoveredFile {
                            path: path.to_path_buf(),
                            relative_to: root.clone(),
                        });
                    }
                }
            }
            return Ok(files);
        }

        // Support individual file paths in addition to directories
        if source.path.is_file() {
            files.push(DiscoveredFile {
                path: source.path.clone(),
                relative_to: source.path.parent().unwrap_or(&source.path).to_path_buf(),
            });
            return Ok(files);
        }

        if source.recursive {
            // Recursive scan using walkdir
            for entry in WalkDir::new(&source.path)
                .follow_links(true)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if entry.file_type().is_file() {
                    let path = entry.path();
                    if Self::matches_patterns(path, &source.patterns) {
                        files.push(DiscoveredFile {
                            path: path.to_path_buf(),
                            relative_to: source.path.clone(),
                        });
                    }
                }
            }
        } else {
            // Non-recursive scan
            for entry in std::fs::read_dir(&source.path)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    let path = entry.path();
                    if Self::matches_patterns(&path, &source.patterns) {
                        files.push(DiscoveredFile {
                            path,
                            relative_to: source.path.clone(),
                        });
                    }
                }
            }
        }

        Ok(files)
    }

    /// Scan multiple sources
    pub fn scan_sources(sources: &[MediaSource]) -> crate::Result<Vec<DiscoveredFile>> {
        let mut all_files = Vec::new();

        for source in sources {
            let files = Self::scan_source(source)?;
            all_files.extend(files);
        }

        Ok(all_files)
    }

    /// Check if file matches any of the patterns
    fn matches_patterns(path: &Path, patterns: &[String]) -> bool {
        if patterns.is_empty() {
            return true;
        }

        let file_name = match path.file_name() {
            Some(name) => name.to_string_lossy().to_lowercase(),
            None => return false,
        };

        patterns.iter().any(|pattern| {
            let pattern = pattern.to_lowercase();
            if pattern.starts_with("*.") {
                let ext = &pattern[1..]; // Remove leading *
                file_name.ends_with(ext)
            } else {
                file_name == pattern
            }
        })
    }

    /// Get media type from file extension
    pub fn get_media_type(path: &Path) -> Option<crate::core::types::MediaType> {
        let ext = path.extension()?.to_str()?.to_lowercase();

        match ext.as_str() {
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "flv" | "wmv" => {
                Some(crate::core::types::MediaType::Video)
            }
            "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "wma" => {
                Some(crate::core::types::MediaType::Audio)
            }
            _ => None,
        }
    }
}

/// Indexing progress callback
pub trait IndexingProgress: Send + Sync {
    fn on_file_discovered(&self, path: &Path);
    fn on_metadata_extracted(&self, path: &Path, duration: chrono::Duration);
    fn on_error(&self, path: &Path, error: &str);
}

/// Simple console progress reporter
pub struct ConsoleProgress;

impl IndexingProgress for ConsoleProgress {
    fn on_file_discovered(&self, path: &Path) {
        tracing::debug!("Discovered: {:?}", path);
    }

    fn on_metadata_extracted(&self, path: &Path, duration: chrono::Duration) {
        tracing::info!("Indexed: {:?} ({}s)", path, duration.num_seconds());
    }

    fn on_error(&self, path: &Path, error: &str) {
        tracing::error!("Error indexing {:?}: {}", path, error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_matches_patterns() {
        assert!(MediaScanner::matches_patterns(
            Path::new("/media/test.mp4"),
            &["*.mp4".to_string()]
        ));

        assert!(!MediaScanner::matches_patterns(
            Path::new("/media/test.mkv"),
            &["*.mp4".to_string()]
        ));

        assert!(MediaScanner::matches_patterns(
            Path::new("/media/test.mkv"),
            &["*.mp4".to_string(), "*.mkv".to_string()]
        ));
    }

    #[test]
    fn test_get_media_type() {
        assert_eq!(
            MediaScanner::get_media_type(Path::new("test.mp4")),
            Some(crate::core::types::MediaType::Video)
        );

        assert_eq!(
            MediaScanner::get_media_type(Path::new("test.mp3")),
            Some(crate::core::types::MediaType::Audio)
        );

        assert!(MediaScanner::get_media_type(Path::new("test.txt")).is_none());
    }
}
