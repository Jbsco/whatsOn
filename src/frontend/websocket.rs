//! Live update client for real-time data
//!
//! Polls the backend API for live updates. WebSocket transport
//! planned for a future phase.

use dioxus::prelude::*;
use crate::frontend::api;
use crate::frontend::platform;
use crate::frontend::types::*;

/// Connection state for the live update client
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    Disconnected,
}

/// Hook for managing live updates via polling
pub fn use_live_updates() -> UseLiveUpdates {
    let connection_state = use_signal(|| ConnectionState::Disconnected);
    let subscribed_channel = use_signal(|| Option::<String>::None);
    let last_message = use_signal(|| Option::<WsServerMessage>::None);

    // Poll for updates every 5 seconds
    use_effect(move || {
        spawn(async move {
            poll_updates(connection_state, subscribed_channel, last_message).await;
        });
    });

    UseLiveUpdates {
        connection_state,
        subscribed_channel,
        last_message,
    }
}

#[derive(Clone, Copy)]
pub struct UseLiveUpdates {
    connection_state: Signal<ConnectionState>,
    subscribed_channel: Signal<Option<String>>,
    last_message: Signal<Option<WsServerMessage>>,
}

impl UseLiveUpdates {
    pub fn connection_state(&self) -> ConnectionState {
        *self.connection_state.read()
    }

    pub fn is_connected(&self) -> bool {
        *self.connection_state.read() == ConnectionState::Connected
    }

    pub fn last_message(&self) -> Option<WsServerMessage> {
        self.last_message.read().clone()
    }

    pub fn subscribe(&mut self, channel_id: String) {
        self.subscribed_channel.set(Some(channel_id));
    }

    pub fn unsubscribe(&mut self) {
        self.subscribed_channel.set(None);
    }
}

/// Poll the backend API for live updates
async fn poll_updates(
    mut state: Signal<ConnectionState>,
    subscribed: Signal<Option<String>>,
    mut last_msg: Signal<Option<WsServerMessage>>,
) {
    state.set(ConnectionState::Connecting);

    // Initial connection check
    match api::get_channels().await {
        Ok(_) => state.set(ConnectionState::Connected),
        Err(_) => {
            state.set(ConnectionState::Disconnected);
            return;
        }
    }

    // Poll loop
    loop {
        platform::sleep_secs(5).await;

        let channel_id = subscribed.read().clone();
        if let Some(id) = channel_id {
            match api::get_current_playback(id.clone()).await {
                Ok(playback) => {
                    last_msg.set(Some(WsServerMessage::PositionUpdated {
                        channel_id: id,
                        position_seconds: playback.position_seconds,
                    }));
                }
                Err(_) => {
                    state.set(ConnectionState::Disconnected);
                }
            }
        }
    }
}
