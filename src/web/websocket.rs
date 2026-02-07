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
use serde_json;

use crate::web::AppState;

/// WebSocket message types — planned for future WebSocket state broadcasting
#[derive(Serialize)]
#[serde(tag = "type")]
#[allow(dead_code)]
enum WsMessage {
    #[serde(rename = "time_update")]
    TimeUpdate { timestamp: String },

    #[serde(rename = "channel_update")]
    ChannelUpdate {
        channel_id: String,
        media_title: String,
        position: i64,
    },

    #[serde(rename = "schedule_update")]
    ScheduleUpdate {
        channel_id: String,
        blocks: Vec<ScheduleBlockMsg>,
    },

    #[serde(rename = "error")]
    Error { message: String },
}

#[derive(Serialize)]
struct ScheduleBlockMsg {
    id: String,
    start_time: String,
    end_time: String,
    title: String,
}

/// WebSocket upgrade handler
pub async fn ws_handler(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

/// Handle WebSocket connection
async fn handle_socket(socket: WebSocket, state: AppState) {
    let (mut sender, mut receiver) = socket.split();

    // Send initial connection message
    let welcome = WsMessage::TimeUpdate {
        timestamp: chrono::Utc::now().to_rfc3339(),
    };

    if let Ok(msg) = serde_json::to_string(&welcome) {
        let _ = sender.send(Message::Text(msg)).await;
    }

    // Handle incoming messages and send periodic updates
    let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(30));

    loop {
        tokio::select! {
            // Receive messages from client
            Some(Ok(msg)) = receiver.next() => {
                if let Message::Text(text) = msg {
                    handle_client_message(&text, &mut sender, &state).await;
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
        }
    }
}

/// Handle messages from the client
async fn handle_client_message(
    text: &str,
    sender: &mut futures::stream::SplitSink<WebSocket, Message>,
    _state: &AppState,
) {
    // Parse client message (e.g., subscribe to channel, request schedule, etc.)
    match text {
        "ping" => {
            let _ = sender.send(Message::Text("pong".to_string())).await;
        }
        _ => {
            // Unknown message
            let error = WsMessage::Error {
                message: format!("Unknown command: {}", text),
            };
            if let Ok(msg) = serde_json::to_string(&error) {
                let _ = sender.send(Message::Text(msg)).await;
            }
        }
    }
}
