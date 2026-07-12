//! Guide grid component for schedule display

use crate::frontend::types::{ChannelInfo, ScheduleBlockInfo, TimelineScale};
use chrono::{DateTime, Duration, Utc};
use dioxus::prelude::*;

/// Guide grid with timeline and schedule blocks
#[component]
pub fn GuideGrid(
    channels: Vec<ChannelInfo>,
    blocks: Vec<ScheduleBlockInfo>,
    scale: TimelineScale,
    selected_channel: Option<String>,
    on_channel_select: EventHandler<String>,
    #[props(default)] on_scale_toggle: Option<EventHandler<()>>,
) -> Element {
    // Calculate time window
    let now = Utc::now();
    let window_start = now - Duration::minutes(30);
    let window_end = window_start + Duration::hours(scale.duration_hours());

    rsx! {
        div {
            class: "guide-container",

            // Guide header with time columns
            div {
                class: "guide-header",
                div {
                    class: "channel-col",
                    "Channel"
                }
                TimeHeader {
                    start: window_start,
                    end: window_end,
                    scale: scale,
                }
            }

            // Guide body with channel rows
            div {
                class: "guide-body",
                for (index, channel) in channels.iter().enumerate() {
                    GuideRow {
                        channel: channel.clone(),
                        channel_number: index + 1,
                        blocks: blocks.clone(),
                        window_start: window_start,
                        window_end: window_end,
                        is_selected: selected_channel.as_ref() == Some(&channel.id),
                        on_select: on_channel_select,
                    }
                }
            }

            // Timeline scale indicator (click to cycle)
            div {
                class: "timeline-scale-indicator",
                title: "Press T or click to change",
                onclick: move |_| {
                    if let Some(handler) = on_scale_toggle.as_ref() {
                        handler.call(());
                    }
                },
                "{scale.duration_hours()}h"
            }
        }
    }
}

/// Time header showing hour markers
#[component]
fn TimeHeader(start: DateTime<Utc>, end: DateTime<Utc>, scale: TimelineScale) -> Element {
    let interval_hours = match scale {
        TimelineScale::FourHours => 1,
        TimelineScale::EightHours => 2,
        TimelineScale::TwentyFourHours => 4,
    };

    let mut markers = Vec::new();
    let mut current = start;

    while current < end {
        markers.push(current);
        current += Duration::hours(interval_hours);
    }

    rsx! {
        div {
            class: "time-cols",
            for time in markers {
                div {
                    class: "time-col",
                    {crate::frontend::fmt_local_hm(time)}
                }
            }
        }
    }
}

/// Individual channel row in the guide
#[component]
fn GuideRow(
    channel: ChannelInfo,
    channel_number: usize,
    blocks: Vec<ScheduleBlockInfo>,
    window_start: DateTime<Utc>,
    window_end: DateTime<Utc>,
    is_selected: bool,
    on_select: EventHandler<String>,
) -> Element {
    // Filter blocks for this channel
    let channel_blocks: Vec<_> = blocks
        .into_iter()
        .filter(|b| b.channel_id == channel.id)
        .collect();

    rsx! {
        div {
            class: "guide-row",

            // Channel info column
            div {
                class: if is_selected { "channel-info selected" } else { "channel-info" },
                onclick: move |_| on_select.call(channel.id.clone()),

                span {
                    class: "channel-number",
                    "{channel_number}"
                }
                span {
                    class: "channel-name",
                    title: "{channel.name}",
                    "{channel.name}"
                }
            }

            // Schedule blocks
            div {
                class: "schedule-blocks",

                // Current time indicator
                CurrentTimeLine {
                    window_start: window_start,
                    window_end: window_end,
                }

                // Schedule blocks
                for block in channel_blocks {
                    ScheduleBlock {
                        block: block,
                        window_start: window_start,
                        window_end: window_end,
                    }
                }
            }
        }
    }
}

/// Individual schedule block
#[component]
fn ScheduleBlock(
    block: ScheduleBlockInfo,
    window_start: DateTime<Utc>,
    window_end: DateTime<Utc>,
) -> Element {
    // Calculate position
    let total_seconds = (window_end - window_start).num_seconds() as f64;
    let offset_seconds = (block.start_time - window_start).num_seconds() as f64;
    let duration_seconds = block.duration_seconds as f64;

    let left_pct = (offset_seconds / total_seconds * 100.0).clamp(0.0, 100.0);
    let width_pct = (duration_seconds / total_seconds * 100.0).clamp(0.0, 100.0 - left_pct);

    // Check if currently playing
    let now = Utc::now();
    let is_current = now >= block.start_time && now < block.end_time;

    let class = if is_current {
        "schedule-block current"
    } else {
        "schedule-block"
    };

    rsx! {
        div {
            class: "{class}",
            style: "left: {left_pct}%; width: {width_pct}%",
            title: "{block.title}",

            span {
                class: "block-title",
                "{block.title}"
            }
            span {
                class: "block-time",
                {crate::frontend::fmt_local_hm(block.start_time)}
            }
        }
    }
}

/// Current time indicator line
#[component]
fn CurrentTimeLine(window_start: DateTime<Utc>, window_end: DateTime<Utc>) -> Element {
    let now = Utc::now();

    if now < window_start || now > window_end {
        return rsx! {};
    }

    let total_seconds = (window_end - window_start).num_seconds() as f64;
    let offset_seconds = (now - window_start).num_seconds() as f64;
    let position_pct = (offset_seconds / total_seconds * 100.0).clamp(0.0, 100.0);

    rsx! {
        div {
            class: "current-time-line",
            style: "left: {position_pct}%",
        }
    }
}
