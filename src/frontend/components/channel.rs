//! Channel card and grid components

use crate::frontend::types::ChannelInfo;
use crate::frontend::Route;
use dioxus::prelude::*;

/// Channel card component - clickable card for channel selection
#[component]
pub fn ChannelCard(channel: ChannelInfo) -> Element {
    rsx! {
        Link {
            to: Route::Channel { id: channel.id.clone() },
            class: "channel-card",

            div {
                class: "channel-card-content",
                h4 {
                    "{channel.name}"
                }
                span {
                    class: "channel-id",
                    "{channel.id}"
                }
                if channel.is_live {
                    span {
                        class: "live-indicator",
                        "● LIVE"
                    }
                }
            }
        }
    }
}

/// Grid of channel cards
#[component]
pub fn ChannelGrid(channels: Vec<ChannelInfo>) -> Element {
    rsx! {
        div {
            class: "channel-grid",
            for channel in channels {
                ChannelCard {
                    channel: channel
                }
            }
        }
    }
}

/// Channel list item for guide view
#[component]
pub fn ChannelListItem(
    channel: ChannelInfo,
    is_selected: bool,
    on_select: EventHandler<()>,
) -> Element {
    let class = if is_selected {
        "channel-info selected"
    } else {
        "channel-info"
    };

    rsx! {
        div {
            class: "{class}",
            onclick: move |_| on_select.call(()),
            // data-channel-id: "{channel.id}"

            span {
                class: "channel-name",
                // title: "{channel.name}",
                "{channel.name}"
            }
        }
    }
}
