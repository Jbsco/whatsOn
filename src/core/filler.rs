/*******************************************************************************
 *  Filler Logic - Gap filling algorithms
 ******************************************************************************/

use crate::core::{
    channel::{CommercialConfig, TrimConfig},
    commercial::CommercialSelector,
    media::MediaItem,
};
use chrono::Duration;

/// Gap analysis result
#[derive(Debug, Clone)]
pub struct GapAnalysis {
    /// Duration of the gap
    pub gap_duration: Duration,
    /// Whether gap can be filled exactly
    pub exact_fit: bool,
    /// Suggested fillers
    pub suggested_fillers: Vec<MediaItem>,
    /// Whether trimming would help
    pub trim_recommended: bool,
    /// Amount to trim if recommended
    pub trim_amount: Duration,
}

/// Gap filler that intelligently fills schedule gaps
pub struct GapFiller {
    commercial_selector: CommercialSelector,
    trim_config: TrimConfig,
}

impl GapFiller {
    pub fn new(commercial_config: CommercialConfig) -> Self {
        let trim_config = commercial_config.trimming.clone();
        Self {
            commercial_selector: CommercialSelector::new(commercial_config),
            trim_config,
        }
    }

    /// Analyze a gap and recommend filling strategy
    pub fn analyze_gap(
        &self,
        gap_duration: Duration,
        _available_media: &[MediaItem],
    ) -> GapAnalysis {
        // Try to fill exactly
        let fillers = self.commercial_selector.select_fillers(gap_duration);
        let filler_duration = CommercialSelector::total_duration(&fillers);

        let exact_fit = filler_duration == gap_duration;
        let remaining = gap_duration - filler_duration;

        // Check if trimming would help
        let trim_recommended = if self.trim_config.enabled && remaining > Duration::zero() {
            remaining <= self.trim_config.max_trim && !fillers.is_empty()
        } else {
            false
        };

        GapAnalysis {
            gap_duration,
            exact_fit,
            suggested_fillers: fillers,
            trim_recommended,
            trim_amount: if trim_recommended {
                remaining
            } else {
                Duration::zero()
            },
        }
    }

    /// Fill a gap with media items
    pub fn fill_gap(&self, gap_duration: Duration) -> Vec<MediaItem> {
        // Get initial selection
        let mut fillers = self.commercial_selector.select_fillers(gap_duration);
        let total_filler_duration = CommercialSelector::total_duration(&fillers);

        // Check if we need to trim
        if total_filler_duration > gap_duration && self.trim_config.enabled {
            let excess = total_filler_duration - gap_duration;
            fillers = self.apply_trimming(fillers, excess);
        }

        fillers
    }

    /// Apply trimming to last item if needed
    fn apply_trimming(&self, mut fillers: Vec<MediaItem>, excess: Duration) -> Vec<MediaItem> {
        if fillers.is_empty() || excess > self.trim_config.max_trim {
            return fillers;
        }

        // Try to trim the last item
        if let Some(_last) = fillers.last_mut() {
            // Note: In real implementation, we'd track trim amount separately
            // since we can't actually modify media files
            // This would be stored in the playback system
        }

        fillers
    }

    /// Get best filler combination for target duration
    pub fn optimize_fillers(&self, target: Duration, tolerance: Duration) -> Vec<MediaItem> {
        let fillers = self.commercial_selector.select_fillers(target);
        let total = CommercialSelector::total_duration(&fillers);

        // If within tolerance, return as-is
        if (target - total).abs() <= tolerance {
            return fillers;
        }

        // Otherwise, try to find better combination
        // This is a simplified greedy approach
        // TODO: Implement more sophisticated optimization (knapsack-style)

        fillers
    }
}

/// Schedule block filler that manages entire blocks
pub struct BlockFiller {
    gap_filler: GapFiller,
}

impl BlockFiller {
    pub fn new(commercial_config: CommercialConfig) -> Self {
        Self {
            gap_filler: GapFiller::new(commercial_config),
        }
    }

    /// Fill a schedule block with primary media and fillers
    pub fn fill_block(
        &self,
        primary_media: &MediaItem,
        block_duration: Duration,
    ) -> Vec<MediaItem> {
        let primary_duration = primary_media.duration;

        if primary_duration >= block_duration {
            // Media fills entire block (or more)
            return vec![primary_media.clone()];
        }

        // Calculate gap
        let gap = block_duration - primary_duration;

        // Get fillers
        let fillers = self.gap_filler.fill_gap(gap);

        // Combine primary with fillers
        let mut result = vec![primary_media.clone()];
        result.extend(fillers);

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gap_analysis() {
        let config = CommercialConfig::default();
        let filler = GapFiller::new(config);

        let analysis = filler.analyze_gap(Duration::minutes(5), &[]);
        assert_eq!(analysis.gap_duration.num_seconds(), 300);
    }
}
