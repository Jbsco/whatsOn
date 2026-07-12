/*******************************************************************************
 *  Commercial Logic - Commercial selection strategies
 ******************************************************************************/

use crate::core::{
    channel::{CommercialConfig, CommercialStrategy},
    media::MediaItem,
    types::MediaType,
};
use chrono::Duration;
use rand::seq::SliceRandom;
use rand::thread_rng;

/// Commercial selector implementing various strategies
pub struct CommercialSelector {
    config: CommercialConfig,
    pools: Vec<MediaPool>,
}

/// Internal media pool representation
struct MediaPool {
    id: String,
    items: Vec<MediaItem>,
    _weight: f32,
}

impl CommercialSelector {
    pub fn new(config: CommercialConfig) -> Self {
        Self {
            config,
            pools: Vec::new(),
        }
    }

    /// Add a media pool
    pub fn add_pool(&mut self, id: impl Into<String>, items: Vec<MediaItem>, weight: f32) {
        self.pools.push(MediaPool {
            id: id.into(),
            items,
            _weight: weight,
        });
    }

    /// Select commercials to fill a time gap
    pub fn select_fillers(&self, target_duration: Duration) -> Vec<MediaItem> {
        match &self.config.strategy {
            CommercialStrategy::Random => self.select_random(target_duration),
            CommercialStrategy::Weighted { weights } => {
                self.select_weighted(target_duration, weights)
            }
            CommercialStrategy::Themed { theme_tags } => {
                self.select_themed(target_duration, theme_tags)
            }
            CommercialStrategy::Sequential { pool_id } => {
                self.select_sequential(target_duration, pool_id)
            }
        }
    }

    fn select_random(&self, target_duration: Duration) -> Vec<MediaItem> {
        let mut selected = Vec::new();
        let mut remaining = target_duration;
        let mut rng = thread_rng();

        // Get all available commercials across all pools
        let all_commercials: Vec<&MediaItem> = self
            .pools
            .iter()
            .flat_map(|p| &p.items)
            .filter(|item| {
                item.media_type == MediaType::Commercial || item.media_type == MediaType::Filler
            })
            .collect();

        // Simple greedy selection
        while remaining > Duration::seconds(10) {
            let candidates: Vec<_> = all_commercials
                .iter()
                .filter(|item| item.duration <= remaining && !self.would_duplicate(&selected, item))
                .copied()
                .collect();

            if candidates.is_empty() {
                break;
            }

            if let Some(&chosen) = candidates.choose(&mut rng) {
                remaining -= chosen.duration;
                selected.push(chosen.clone());
            }
        }

        selected
    }

    fn select_weighted(
        &self,
        target_duration: Duration,
        _weights: &std::collections::HashMap<String, f32>,
    ) -> Vec<MediaItem> {
        // TODO: Implement weighted selection based on pool weights
        self.select_random(target_duration)
    }

    fn select_themed(&self, target_duration: Duration, theme_tags: &[String]) -> Vec<MediaItem> {
        // Filter items by theme tags
        let themed_items: Vec<&MediaItem> = self
            .pools
            .iter()
            .flat_map(|p| &p.items)
            .filter(|item| item.has_tags(theme_tags))
            .collect();

        let mut selected = Vec::new();
        let mut remaining = target_duration;
        let mut rng = thread_rng();

        while remaining > Duration::seconds(10) {
            let candidates: Vec<_> = themed_items
                .iter()
                .filter(|item| item.duration <= remaining && !self.would_duplicate(&selected, item))
                .copied()
                .collect();

            if candidates.is_empty() {
                // Fall back to any commercial
                break;
            }

            if let Some(&chosen) = candidates.choose(&mut rng) {
                remaining -= chosen.duration;
                selected.push(chosen.clone());
            }
        }

        // Fill remaining with random selection
        if remaining > Duration::seconds(10) {
            selected.extend(self.select_random(remaining));
        }

        selected
    }

    fn select_sequential(&self, target_duration: Duration, pool_id: &str) -> Vec<MediaItem> {
        // Find the specified pool and select sequentially
        if let Some(pool) = self.pools.iter().find(|p| p.id == pool_id) {
            let mut selected = Vec::new();
            let mut remaining = target_duration;

            for item in &pool.items {
                if item.duration <= remaining {
                    remaining -= item.duration;
                    selected.push(item.clone());

                    if remaining < Duration::seconds(10) {
                        break;
                    }
                }
            }

            selected
        } else {
            // Pool not found, fall back to random
            self.select_random(target_duration)
        }
    }

    /// Check if adding this item would violate deduplication rules
    fn would_duplicate(&self, selected: &[MediaItem], candidate: &MediaItem) -> bool {
        let window = self.config.deduplication.window;
        let max_repeats = self.config.deduplication.max_repeats;

        let recent_plays = selected
            .iter()
            .filter(|item| item.id == candidate.id)
            .count();

        if recent_plays >= max_repeats as usize {
            return true;
        }

        // Check if already played recently (globally)
        if candidate.played_within(window) {
            return true;
        }

        false
    }

    /// Get total duration of selected fillers
    pub fn total_duration(items: &[MediaItem]) -> Duration {
        items
            .iter()
            .map(|item| item.duration)
            .fold(Duration::zero(), |acc, d| acc + d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::MediaId;
    use std::path::PathBuf;

    fn _create_test_commercial(id: &str, duration_secs: i64) -> MediaItem {
        MediaItem::new(
            MediaId::new(id),
            PathBuf::from(format!("/media/{}.mp4", id)),
            Duration::seconds(duration_secs),
            MediaType::Commercial,
        )
    }

    #[test]
    fn test_commercial_selector_creation() {
        let config = CommercialConfig::default();
        let selector = CommercialSelector::new(config);
        assert!(selector.pools.is_empty());
    }
}
