-- Initial database schema
-- Migration: 001_initial.sql

-- Media items table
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

-- Indexes for common queries
CREATE INDEX IF NOT EXISTS idx_media_type ON media_items(media_type);
CREATE INDEX IF NOT EXISTS idx_path ON media_items(path);
CREATE INDEX IF NOT EXISTS idx_last_played ON media_items(last_played);

-- Channel playback positions
CREATE TABLE IF NOT EXISTS channel_positions (
    channel_id TEXT PRIMARY KEY,
    media_id TEXT NOT NULL,
    position_ms INTEGER NOT NULL,
    updated_at TEXT NOT NULL
);

-- Schedule cache
CREATE TABLE IF NOT EXISTS schedule_cache (
    id TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL,
    date TEXT NOT NULL,
    blocks_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_schedule_channel ON schedule_cache(channel_id);
CREATE INDEX IF NOT EXISTS idx_schedule_date ON schedule_cache(date);
