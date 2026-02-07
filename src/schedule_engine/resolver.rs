/*******************************************************************************
 *  Schedule Resolver - Gap detection and timing resolution
 ******************************************************************************/

use crate::schedule_engine::generator::ScheduleBlock;
use chrono::Duration;

/// Gap analysis result
#[derive(Debug, Clone)]
pub struct GapInfo {
    pub block_id: String,
    pub gap_duration: Duration,
    pub is_undershoot: bool, // true if content shorter than block
    pub is_overshoot: bool,  // true if content longer than block
}

/// Schedule resolver for timing adjustments
pub struct ScheduleResolver;

impl ScheduleResolver {
    /// Analyze schedule for timing gaps
    pub fn analyze_gaps(schedule: &[ScheduleBlock]) -> Vec<GapInfo> {
        schedule
            .iter()
            .map(|block| {
                let primary_duration = block.primary_media.duration;
                let block_duration = block.end_time - block.start_time;
                let gap = block_duration - primary_duration;

                GapInfo {
                    block_id: block.id.0.clone(),
                    gap_duration: gap,
                    is_undershoot: gap > Duration::zero(),
                    is_overshoot: gap < Duration::zero(),
                }
            })
            .collect()
    }

    /// Calculate timing adjustments needed
    pub fn calculate_adjustments(gaps: &[GapInfo], tolerance: Duration) -> Vec<TimingAdjustment> {
        gaps.iter()
            .filter(|g| g.gap_duration.abs() > tolerance)
            .map(|g| {
                if g.is_undershoot {
                    TimingAdjustment::AddFillers {
                        block_id: g.block_id.clone(),
                        duration: g.gap_duration,
                    }
                } else {
                    TimingAdjustment::ExtendBlock {
                        block_id: g.block_id.clone(),
                        duration: g.gap_duration.abs(),
                    }
                }
            })
            .collect()
    }
}

/// Timing adjustment actions
#[derive(Debug, Clone)]
pub enum TimingAdjustment {
    AddFillers {
        block_id: String,
        duration: Duration,
    },
    ExtendBlock {
        block_id: String,
        duration: Duration,
    },
    TrimMedia {
        block_id: String,
        amount: Duration,
    },
    NudgeStart {
        block_id: String,
        amount: Duration,
    },
}
