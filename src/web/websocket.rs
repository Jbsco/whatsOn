/*******************************************************************************
 *  WebSocket Handler - Real-time updates to web clients
 ******************************************************************************/

use axum::{
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    extract::State,
    response::IntoResponse,
};
use futures::{sink::SinkExt, stream::StreamExt};
use serde::Serialize;
use std::collections::HashSet;

use crate::shared_state::StateUpdate;
use crate::web::AppState;

/// WebSocket message types sent to clients
#[derive(Serialize)]
#[serde(tag = "type")]
pub enum WsMessage {
    #[serde(rename = "time_update")]
    TimeUpdate { timestamp: String },

    #[serde(rename = "channel_update")]
    ChannelUpdate {
        channel_id: String,
        media_title: String,
        position: i64,
    },

    #[serde(rename = "schedule_update")]
    ScheduleUpdate { channel_id: String },

    #[serde(rename = "error")]
    Error { message: String },
}

/// Convert a StateUpdate to an optional WsMessage, filtered by subscriptions.
/// Empty subscriptions = receive all channels.
pub fn convert_state_update(
    update: &StateUpdate,
    subscriptions: &HashSet<String>,
) -> Option<WsMessage> {
    match update {
        StateUpdate::PlaybackStarted { channel_id, block } => {
            if !subscriptions.is_empty() && !subscriptions.contains(channel_id) {
                return None;
            }
            Some(WsMessage::ChannelUpdate {
                channel_id: channel_id.clone(),
                media_title: block.primary_media.display_name(),
                position: 0,
            })
        }
        StateUpdate::PositionUpdated {
            channel_id,
            position,
        } => {
            if !subscriptions.is_empty() && !subscriptions.contains(channel_id) {
                return None;
            }
            Some(WsMessage::ChannelUpdate {
                channel_id: channel_id.clone(),
                media_title: String::new(),
                position: position.num_seconds(),
            })
        }
        StateUpdate::ScheduleUpdated { channel_id } => {
            if !subscriptions.is_empty() && !subscriptions.contains(channel_id) {
                return None;
            }
            Some(WsMessage::ScheduleUpdate {
                channel_id: channel_id.clone(),
            })
        }
        // Other updates (Paused, Resumed, MediaIndexed) not forwarded to WS clients
        _ => None,
    }
}

/// WebSocket upgrade handler
pub async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

/// Handle WebSocket connection
async fn handle_socket(socket: WebSocket, state: AppState) {
    let (mut sender, mut receiver) = socket.split();

    // Subscribe to broadcast channel
    let mut rx = state.subscribe();

    // Per-client channel subscriptions (empty = all)
    let mut subscriptions: HashSet<String> = HashSet::new();

    // Send initial connection message
    let welcome = WsMessage::TimeUpdate {
        timestamp: chrono::Utc::now().to_rfc3339(),
    };

    if let Ok(msg) = serde_json::to_string(&welcome) {
        let _ = sender.send(Message::Text(msg)).await;
    }

    // Handle incoming messages, periodic updates, and broadcast state changes
    let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(30));

    loop {
        tokio::select! {
            // Receive messages from client
            Some(Ok(msg)) = receiver.next() => {
                if let Message::Text(text) = msg {
                    handle_client_message(&text, &mut sender, &mut subscriptions).await;
                }
            }

            // Send periodic time updates
            _ = interval.tick() => {
                let update = WsMessage::TimeUpdate {
                    timestamp: chrono::Utc::now().to_rfc3339(),
                };

                if let Ok(msg) = serde_json::to_string(&update) {
                    if sender.send(Message::Text(msg)).await.is_err() {
                        break; // Client disconnected
                    }
                }
            }

            // Forward broadcast state updates to this client
            result = rx.recv() => {
                match result {
                    Ok(update) => {
                        if let Some(ws_msg) = convert_state_update(&update, &subscriptions) {
                            if let Ok(msg) = serde_json::to_string(&ws_msg) {
                                if sender.send(Message::Text(msg)).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::debug!("WebSocket client lagged by {} messages", n);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        break;
                    }
                }
            }
        }
    }
}

/// Handle messages from the client
async fn handle_client_message(
    text: &str,
    sender: &mut futures::stream::SplitSink<WebSocket, Message>,
    subscriptions: &mut HashSet<String>,
) {
    if text == "ping" {
        let _ = sender.send(Message::Text("pong".to_string())).await;
    } else if let Some(channel_id) = text.strip_prefix("subscribe:") {
        subscriptions.insert(channel_id.to_string());
        tracing::debug!("Client subscribed to channel '{}'", channel_id);
    } else if let Some(channel_id) = text.strip_prefix("unsubscribe:") {
        subscriptions.remove(channel_id);
        tracing::debug!("Client unsubscribed from channel '{}'", channel_id);
    } else {
        let error = WsMessage::Error {
            message: format!("Unknown command: {}", text),
        };
        if let Ok(msg) = serde_json::to_string(&error) {
            let _ = sender.send(Message::Text(msg)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::media::MediaItem;
    use crate::core::types::{MediaId, MediaType};
    use crate::schedule_engine::generator::ScheduleBlock;
    use crate::core::types::{BlockId, ChannelId};
    use chrono::{Duration, Utc};
    use std::path::PathBuf;

    fn make_test_block(channel: &str, title: &str) -> Box<ScheduleBlock> {
        let mut media = MediaItem::new(
            MediaId::new("test"),
            PathBuf::from("/test.mkv"),
            Duration::minutes(30),
            MediaType::Episode,
        );
        media.metadata.title = Some(title.to_string());
        Box::new(ScheduleBlock {
            id: BlockId::generate(),
            channel_id: ChannelId::new(channel),
            start_time: Utc::now(),
            end_time: Utc::now() + Duration::minutes(30),
            primary_media: media,
            fill_media: vec![],
        })
    }

    #[test]
    fn test_convert_no_filter_receives_all() {
        let subs = HashSet::new(); // empty = all
        let update = StateUpdate::PlaybackStarted {
            channel_id: "ch1".to_string(),
            block: make_test_block("ch1", "Test Show"),
        };
        let result = convert_state_update(&update, &subs);
        assert!(result.is_some());
    }

    #[test]
    fn test_convert_filters_by_subscription() {
        let mut subs = HashSet::new();
        subs.insert("ch2".to_string());

        let update = StateUpdate::PlaybackStarted {
            channel_id: "ch1".to_string(),
            block: make_test_block("ch1", "Test Show"),
        };
        let result = convert_state_update(&update, &subs);
        assert!(result.is_none());
    }

    #[test]
    fn test_convert_matching_subscription() {
        let mut subs = HashSet::new();
        subs.insert("ch1".to_string());

        let update = StateUpdate::PlaybackStarted {
            channel_id: "ch1".to_string(),
            block: make_test_block("ch1", "Test Show"),
        };
        let result = convert_state_update(&update, &subs);
        assert!(result.is_some());
    }

    #[test]
    fn test_convert_position_update() {
        let subs = HashSet::new();
        let update = StateUpdate::PositionUpdated {
            channel_id: "ch1".to_string(),
            position: Duration::minutes(5),
        };
        let result = convert_state_update(&update, &subs);
        assert!(result.is_some());
    }

    #[test]
    fn test_convert_schedule_update() {
        let subs = HashSet::new();
        let update = StateUpdate::ScheduleUpdated {
            channel_id: "ch1".to_string(),
        };
        let result = convert_state_update(&update, &subs);
        assert!(result.is_some());
    }

    #[test]
    fn test_convert_paused_not_forwarded() {
        let subs = HashSet::new();
        let update = StateUpdate::PlaybackPaused {
            channel_id: "ch1".to_string(),
        };
        let result = convert_state_update(&update, &subs);
        assert!(result.is_none());
    }
}
