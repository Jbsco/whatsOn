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

/// One source's scan. A path listed in `unreadable` could not be read, so
/// what lies under it is unknown, not absent.
#[derive(Debug, Default)]
pub struct SourceScan {
    pub files: Vec<DiscoveredFile>,
    /// The directory that was read (the source path itself for a single file)
    pub root: PathBuf,
    /// Paths that failed to read, each with its error
    pub unreadable: Vec<(PathBuf, String)>,
    /// The root was read and holds no entry at all
    pub root_empty: bool,
}

/// Media scanner for filesystem traversal
pub struct MediaScanner;

impl MediaScanner {
    /// Scan a media source: every matching file, plus the paths that could
    /// not be read. If the source path is a file (not a directory), the scan
    /// is that file.
    pub fn scan_source(source: &MediaSource) -> SourceScan {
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
            return Self::walk(root, &source.patterns, |path| {
                path.file_name()
                    .map(|f| names.contains(&f.to_string_lossy().to_lowercase()))
                    .unwrap_or(false)
            });
        }

        // Support individual file paths in addition to directories
        if source.path.is_file() {
            return SourceScan {
                files: vec![DiscoveredFile {
                    path: source.path.clone(),
                    relative_to: source.path.parent().unwrap_or(&source.path).to_path_buf(),
                }],
                root: source.path.clone(),
                ..Default::default()
            };
        }

        if source.recursive {
            return Self::walk(source.path.clone(), &source.patterns, |_| true);
        }

        // Non-recursive scan
        let mut scan = SourceScan {
            root: source.path.clone(),
            ..Default::default()
        };
        let entries = match std::fs::read_dir(&source.path) {
            Ok(entries) => entries,
            Err(e) => {
                scan.unreadable.push((source.path.clone(), e.to_string()));
                return scan;
            }
        };
        let mut seen = 0usize;
        for entry in entries {
            seen += 1;
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    scan.unreadable.push((source.path.clone(), e.to_string()));
                    continue;
                }
            };
            let path = entry.path();
            match entry.file_type() {
                Ok(ft) if ft.is_file() => {
                    if Self::matches_patterns(&path, &source.patterns) {
                        scan.files.push(DiscoveredFile {
                            path,
                            relative_to: source.path.clone(),
                        });
                    }
                }
                Ok(_) => {}
                Err(e) => scan.unreadable.push((path, e.to_string())),
            }
        }
        scan.root_empty = seen == 0;
        scan
    }

    /// Walk `root` recursively, keeping files that match `patterns` and
    /// `wanted`. Walk errors are recorded, never dropped: a directory that
    /// fails to open says nothing about the files under it.
    fn walk(root: PathBuf, patterns: &[String], wanted: impl Fn(&Path) -> bool) -> SourceScan {
        let mut scan = SourceScan {
            root: root.clone(),
            ..Default::default()
        };
        let mut seen = 0usize;
        for entry in WalkDir::new(&root).follow_links(true) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    let at = e
                        .path()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| root.clone());
                    scan.unreadable.push((at, e.to_string()));
                    continue;
                }
            };
            if entry.depth() > 0 {
                seen += 1;
            }
            if entry.file_type().is_file() {
                let path = entry.path();
                if wanted(path) && Self::matches_patterns(path, patterns) {
                    scan.files.push(DiscoveredFile {
                        path: path.to_path_buf(),
                        relative_to: root.clone(),
                    });
                }
            }
        }
        scan.root_empty = seen == 0 && scan.unreadable.is_empty();
        scan
    }

    /// Scan multiple sources
    pub fn scan_sources(sources: &[MediaSource]) -> Vec<DiscoveredFile> {
        sources
            .iter()
            .flat_map(|source| Self::scan_source(source).files)
            .collect()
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
    fn test_scan_reports_a_missing_root_as_unreadable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("some-show");
        for recursive in [true, false] {
            let mut source = MediaSource::new(root.clone());
            source.recursive = recursive;
            let scan = MediaScanner::scan_source(&source);
            assert!(scan.files.is_empty());
            assert_eq!(scan.unreadable.len(), 1, "recursive={recursive}");
            assert_eq!(scan.unreadable[0].0, root);
            assert!(!scan.root_empty);
        }
    }

    #[test]
    fn test_scan_tells_an_empty_root_from_a_root_without_media() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("some-show");
        std::fs::create_dir_all(&root).unwrap();
        for recursive in [true, false] {
            let mut source = MediaSource::new(root.clone());
            source.recursive = recursive;
            assert!(MediaScanner::scan_source(&source).root_empty);
        }
        std::fs::create_dir_all(root.join("Season 01")).unwrap();
        for recursive in [true, false] {
            let mut source = MediaSource::new(root.clone());
            source.recursive = recursive;
            let scan = MediaScanner::scan_source(&source);
            assert!(!scan.root_empty, "recursive={recursive}");
            assert!(scan.unreadable.is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_scan_reports_a_dangling_link_and_keeps_walking() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("some-show");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Some Show - S01E01.mkv"), b"x").unwrap();
        let link = root.join("Season 02");
        std::os::unix::fs::symlink(tmp.path().join("not-mounted"), &link).unwrap();

        let scan = MediaScanner::scan_source(&MediaSource::new(root));

        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.unreadable.len(), 1);
        assert_eq!(scan.unreadable[0].0, link);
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
