/*******************************************************************************
 *  Database - SQLite persistence for media index
 ******************************************************************************/

use crate::core::{
    media::{MediaItem, MediaMetadata},
    types::{MediaId, MediaType},
};
use chrono::{DateTime, Utc};
use sqlx::{sqlite::SqlitePoolOptions, Pool, Sqlite};
use std::path::Path;

/// Database connection manager
#[derive(Clone)]
pub struct MediaDatabase {
    pool: Pool<Sqlite>,
}

impl MediaDatabase {
    /// Initialize database connection
    pub async fn new<P: AsRef<Path>>(path: P) -> crate::Result<Self> {
        // Ensure parent directory exists
        let path_ref = path.as_ref();
        if let Some(parent) = path_ref.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let path_str = path_ref.to_string_lossy();
        let connection_string = format!("sqlite:{}?mode=rwc", path_str);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect(&connection_string)
            .await?;

        let db = Self { pool };
        db.init_schema().await?;

        Ok(db)
    }

    /// Initialize in-memory database (for demo/testing)
    pub async fn new_in_memory() -> crate::Result<Self> {
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect("sqlite::memory:")
            .await?;

        let db = Self { pool };
        db.init_schema().await?;

        Ok(db)
    }

    /// Initialize database schema
    async fn init_schema(&self) -> crate::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS media_items (
                id TEXT PRIMARY KEY,
                path TEXT UNIQUE NOT NULL,
                duration_ms INTEGER NOT NULL,
                media_type TEXT NOT NULL,
                title TEXT,
                episode_number INTEGER,
                season_number INTEGER,
                description TEXT,
                codec TEXT,
                resolution_width INTEGER,
                resolution_height INTEGER,
                frame_rate REAL,
                bitrate INTEGER,
                tags TEXT,
                last_played TEXT,
                play_count INTEGER DEFAULT 0,
                indexed_at TEXT NOT NULL
            );
            
            CREATE INDEX IF NOT EXISTS idx_media_type ON media_items(media_type);
            CREATE INDEX IF NOT EXISTS idx_path ON media_items(path);
            "#,
        )
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Insert or update media item
    pub async fn upsert_media(&self, item: &MediaItem) -> crate::Result<()> {
        let resolution = item.metadata.resolution;

        sqlx::query(
            r#"
            INSERT INTO media_items (
                id, path, duration_ms, media_type, title, episode_number, season_number,
                description, codec, resolution_width, resolution_height, frame_rate, bitrate,
                tags, last_played, play_count, indexed_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
            ON CONFLICT(path) DO UPDATE SET
                duration_ms = excluded.duration_ms,
                title = excluded.title,
                episode_number = excluded.episode_number,
                season_number = excluded.season_number,
                description = excluded.description,
                codec = excluded.codec,
                resolution_width = excluded.resolution_width,
                resolution_height = excluded.resolution_height,
                frame_rate = excluded.frame_rate,
                bitrate = excluded.bitrate,
                tags = excluded.tags,
                indexed_at = excluded.indexed_at
            "#,
        )
        .bind(&item.id.0)
        .bind(item.path.to_string_lossy().as_ref())
        .bind(item.duration.num_milliseconds())
        .bind(format!("{:?}", item.media_type))
        .bind(&item.metadata.title)
        .bind(item.metadata.episode_number)
        .bind(item.metadata.season_number)
        .bind(&item.metadata.description)
        .bind(&item.metadata.codec)
        .bind(resolution.map(|r| r.0 as i32))
        .bind(resolution.map(|r| r.1 as i32))
        .bind(item.metadata.frame_rate)
        .bind(item.metadata.bitrate.map(|b| b as i64))
        .bind(item.tags.join(","))
        .bind(item.last_played.map(|t| t.to_rfc3339()))
        .bind(item.play_count as i32)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Get media by ID
    pub async fn get_media(&self, id: &MediaId) -> crate::Result<Option<MediaItem>> {
        let row = sqlx::query_as::<_, MediaRow>("SELECT * FROM media_items WHERE id = ?1")
            .bind(&id.0)
            .fetch_optional(&self.pool)
            .await?;

        Ok(row.map(|r| r.into()))
    }

    /// Get media by path
    pub async fn get_by_path(&self, path: &Path) -> crate::Result<Option<MediaItem>> {
        let row = sqlx::query_as::<_, MediaRow>("SELECT * FROM media_items WHERE path = ?1")
            .bind(path.to_string_lossy().as_ref())
            .fetch_optional(&self.pool)
            .await?;

        Ok(row.map(|r| r.into()))
    }

    /// Get all media items
    pub async fn get_all_media(&self) -> crate::Result<Vec<MediaItem>> {
        let rows = sqlx::query_as::<_, MediaRow>("SELECT * FROM media_items ORDER BY path")
            .fetch_all(&self.pool)
            .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Get media by type
    pub async fn get_by_type(&self, media_type: MediaType) -> crate::Result<Vec<MediaItem>> {
        let rows = sqlx::query_as::<_, MediaRow>("SELECT * FROM media_items WHERE media_type = ?1")
            .bind(format!("{:?}", media_type))
            .fetch_all(&self.pool)
            .await?;

        Ok(rows.into_iter().map(|r| r.into()).collect())
    }

    /// Update play statistics
    pub async fn mark_played(&self, id: &MediaId) -> crate::Result<()> {
        sqlx::query(
            "UPDATE media_items SET last_played = ?1, play_count = play_count + 1 WHERE id = ?2",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(&id.0)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Delete media by ID
    pub async fn delete_media(&self, id: &MediaId) -> crate::Result<()> {
        sqlx::query("DELETE FROM media_items WHERE id = ?1")
            .bind(&id.0)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    /// Get count of media items
    pub async fn count(&self) -> crate::Result<i64> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM media_items")
            .fetch_one(&self.pool)
            .await?;

        Ok(count)
    }

    /// Most recent index write (RFC3339): the library's last-indexed
    /// timestamp for status reporting (#163). None on an empty table.
    pub async fn latest_indexed_at(&self) -> crate::Result<Option<String>> {
        let latest: Option<String> = sqlx::query_scalar("SELECT MAX(indexed_at) FROM media_items")
            .fetch_one(&self.pool)
            .await?;
        Ok(latest)
    }

    /// All indexed file paths (cheap — used for incremental index skip/prune)
    pub async fn get_all_paths(&self) -> crate::Result<Vec<String>> {
        let paths: Vec<String> = sqlx::query_scalar("SELECT path FROM media_items")
            .fetch_all(&self.pool)
            .await?;
        Ok(paths)
    }

    /// Delete rows for the given paths (used to prune files gone from disk)
    pub async fn delete_paths(&self, paths: &[String]) -> crate::Result<u64> {
        let mut deleted = 0u64;
        // Batch to stay under SQLite's bind-parameter limit.
        for chunk in paths.chunks(500) {
            let mut query =
                sqlx::QueryBuilder::<Sqlite>::new("DELETE FROM media_items WHERE path IN (");
            let mut list = query.separated(", ");
            for p in chunk {
                list.push_bind(p);
            }
            list.push_unseparated(")");
            deleted += query.build().execute(&self.pool).await?.rows_affected();
        }
        Ok(deleted)
    }

    /// Close database connection
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// Database row representation
#[derive(sqlx::FromRow)]
struct MediaRow {
    id: String,
    path: String,
    duration_ms: i64,
    media_type: String,
    title: Option<String>,
    episode_number: Option<i32>,
    season_number: Option<i32>,
    description: Option<String>,
    codec: Option<String>,
    resolution_width: Option<i32>,
    resolution_height: Option<i32>,
    frame_rate: Option<f64>,
    bitrate: Option<i64>,
    tags: Option<String>,
    last_played: Option<String>,
    play_count: i32,
    #[allow(dead_code)]
    indexed_at: String,
}

impl From<MediaRow> for MediaItem {
    fn from(row: MediaRow) -> Self {
        use chrono::Duration;

        let metadata = MediaMetadata {
            title: row.title,
            episode_number: row.episode_number.map(|n| n as u32),
            season_number: row.season_number.map(|n| n as u32),
            description: row.description,
            codec: row.codec,
            resolution: match (row.resolution_width, row.resolution_height) {
                (Some(w), Some(h)) => Some((w as u32, h as u32)),
                _ => None,
            },
            frame_rate: row.frame_rate,
            bitrate: row.bitrate.map(|b| b as u64),
        };

        let tags = row
            .tags
            .map(|t| t.split(',').map(|s| s.to_string()).collect())
            .unwrap_or_default();

        let last_played = row
            .last_played
            .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        Self {
            id: MediaId::new(row.id),
            path: PathBuf::from(row.path),
            duration: Duration::milliseconds(row.duration_ms),
            media_type: parse_media_type(&row.media_type),
            metadata,
            tags,
            last_played,
            play_count: row.play_count as u32,
        }
    }
}

fn parse_media_type(s: &str) -> MediaType {
    match s {
        "Video" => MediaType::Video,
        "Audio" => MediaType::Audio,
        "Commercial" => MediaType::Commercial,
        "Filler" => MediaType::Filler,
        "MusicVideo" => MediaType::MusicVideo,
        "Movie" => MediaType::Movie,
        "Episode" => MediaType::Episode,
        _ => MediaType::Video,
    }
}

use std::path::PathBuf;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn item(path: &str) -> MediaItem {
        MediaItem::new(
            MediaId::generate(),
            PathBuf::from(path),
            Duration::seconds(60),
            MediaType::Video,
        )
    }

    #[tokio::test]
    async fn test_paths_roundtrip_and_prune() {
        let db = MediaDatabase::new_in_memory().await.unwrap();
        for p in ["/m/a.mkv", "/m/b.mkv", "/m/c.mkv"] {
            db.upsert_media(&item(p)).await.unwrap();
        }
        let mut paths = db.get_all_paths().await.unwrap();
        paths.sort();
        assert_eq!(paths, vec!["/m/a.mkv", "/m/b.mkv", "/m/c.mkv"]);

        // prune two (one nonexistent — must not error)
        let deleted = db
            .delete_paths(&["/m/a.mkv".into(), "/m/c.mkv".into(), "/nope".into()])
            .await
            .unwrap();
        assert_eq!(deleted, 2);
        assert_eq!(db.get_all_paths().await.unwrap(), vec!["/m/b.mkv"]);
    }

    #[tokio::test]
    async fn test_prune_spans_statement_batches() {
        let db = MediaDatabase::new_in_memory().await.unwrap();
        for p in ["/m/a.mkv", "/m/b.mkv", "/m/c.mkv"] {
            db.upsert_media(&item(p)).await.unwrap();
        }
        // More paths than one DELETE takes, with stored ones at both ends.
        let mut gone: Vec<String> = (0..1200).map(|i| format!("/gone/{i}.mkv")).collect();
        gone.insert(0, "/m/a.mkv".into());
        gone.push("/m/c.mkv".into());
        assert_eq!(db.delete_paths(&gone).await.unwrap(), 2);
        assert_eq!(db.get_all_paths().await.unwrap(), vec!["/m/b.mkv"]);
    }

    #[tokio::test]
    async fn test_file_database_keeps_every_column_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("media.db");
        let mut stored = item("/m/Show A/Show A - S02E03.mkv");
        stored.media_type = MediaType::Episode;
        stored.metadata.title = Some("Show A".into());
        stored.metadata.episode_number = Some(3);
        stored.metadata.season_number = Some(2);
        stored.metadata.description = Some("An episode".into());
        stored.metadata.codec = Some("h264".into());
        stored.metadata.resolution = Some((1920, 1080));
        stored.metadata.frame_rate = Some(23.976);
        stored.metadata.bitrate = Some(4_500_000_000);
        stored.tags = vec!["drama".into(), "weekly".into()];

        let db = MediaDatabase::new(&path).await.unwrap();
        db.upsert_media(&stored).await.unwrap();
        db.mark_played(&stored.id).await.unwrap();
        db.close().await;

        let db = MediaDatabase::new(&path).await.unwrap();
        let read = db.get_media(&stored.id).await.unwrap().unwrap();
        assert_eq!(read.path, stored.path);
        assert_eq!(read.duration, stored.duration);
        assert_eq!(read.media_type, MediaType::Episode);
        assert_eq!(read.metadata.title, stored.metadata.title);
        assert_eq!(read.metadata.episode_number, Some(3));
        assert_eq!(read.metadata.season_number, Some(2));
        assert_eq!(read.metadata.description, stored.metadata.description);
        assert_eq!(read.metadata.codec, stored.metadata.codec);
        assert_eq!(read.metadata.resolution, Some((1920, 1080)));
        assert_eq!(read.metadata.frame_rate, Some(23.976));
        assert_eq!(read.metadata.bitrate, Some(4_500_000_000));
        assert_eq!(read.tags, stored.tags);
        assert_eq!(read.play_count, 1);
        assert!(read.last_played.is_some());
        assert_eq!(db.count().await.unwrap(), 1);
        assert!(db.latest_indexed_at().await.unwrap().is_some());

        // init_schema sends three statements in one query: all of them ran.
        let indexes: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'idx_%' ORDER BY name",
        )
        .fetch_all(&db.pool)
        .await
        .unwrap();
        assert_eq!(indexes, vec!["idx_media_type", "idx_path"]);
    }
}
