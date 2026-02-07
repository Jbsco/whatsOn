/*******************************************************************************
 *  Shared State - Shared application state between web and GUI interfaces
 ******************************************************************************/

use crate::core::config::AppConfig;
use crate::indexer::database::MediaDatabase;
use crate::schedule_engine::player::{PlaybackState, PlayerController};
use crate::schedule_engine::generator::ScheduleBlock;
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, RwLock};

/// Shared application state that both web and GUI can access
#[derive(Clone)]
pub struct SharedAppState {
    /// Application configuration
    pub config: AppConfig,
    
    /// Database connection
    pub db: MediaDatabase,
    
    /// Current playback states for all channels
    pub playback_states: Arc<RwLock<HashMap<String, ChannelPlaybackState>>>,
    
    /// Broadcast channel for real-time updates
    pub update_tx: broadcast::Sender<StateUpdate>,
}

/// Playback state for a single channel
#[derive(Debug, Clone)]
pub struct ChannelPlaybackState {
    pub channel_id: String,
    pub current_block: Option<ScheduleBlock>,
    pub playback_position: chrono::Duration,
    pub is_playing: bool,
    pub last_updated: DateTime<Utc>,
}

/// State update events broadcast to all listeners
#[derive(Debug, Clone)]
pub enum StateUpdate {
    /// Playback started on a channel
    PlaybackStarted {
        channel_id: String,
        block: ScheduleBlock,
    },
    
    /// Playback position updated
    PositionUpdated {
        channel_id: String,
        position: chrono::Duration,
    },
    
    /// Playback paused
    PlaybackPaused {
        channel_id: String,
    },
    
    /// Playback resumed
    PlaybackResumed {
        channel_id: String,
    },
    
    /// Schedule regenerated
    ScheduleUpdated {
        channel_id: String,
    },
    
    /// Media indexed
    MediaIndexed {
        count: usize,
    },
}

impl SharedAppState {
    /// Create new shared state
    pub fn new(config: AppConfig, db: MediaDatabase) -> Self {
        let (update_tx, _) = broadcast::channel(100);
        
        Self {
            config,
            db,
            playback_states: Arc::new(RwLock::new(HashMap::new())),
            update_tx,
        }
    }
    
    /// Get playback state for a channel
    pub async fn get_playback_state(&self, channel_id: &str) -> Option<ChannelPlaybackState> {
        let states = self.playback_states.read().await;
        states.get(channel_id).cloned()
    }
    
    /// Update playback state for a channel
    pub async fn update_playback_state(&self, state: ChannelPlaybackState) {
        let mut states = self.playback_states.write().await;
        states.insert(state.channel_id.clone(), state);
    }
    
    /// Subscribe to state updates
    pub fn subscribe(&self) -> broadcast::Receiver<StateUpdate> {
        self.update_tx.subscribe()
    }
    
    /// Broadcast a state update
    pub fn broadcast(&self, update: StateUpdate) {
        let _ = self.update_tx.send(update);
    }
    
    /// Get all channel states
    pub async fn get_all_states(&self) -> HashMap<String, ChannelPlaybackState> {
        self.playback_states.read().await.clone()
    }
}

/// Schedule engine that updates shared state
pub struct SharedScheduleEngine {
    state: SharedAppState,
}

impl SharedScheduleEngine {
    pub fn new(state: SharedAppState) -> Self {
        Self { state }
    }
    
    /// Start playback on a channel
    pub async fn start_playback(&self, channel_id: &str, block: ScheduleBlock) {
        let playback_state = ChannelPlaybackState {
            channel_id: channel_id.to_string(),
            current_block: Some(block.clone()),
            playback_position: chrono::Duration::zero(),
            is_playing: true,
            last_updated: Utc::now(),
        };
        
        self.state.update_playback_state(playback_state).await;
        self.state.broadcast(StateUpdate::PlaybackStarted {
            channel_id: channel_id.to_string(),
            block,
        });
    }
    
    /// Update playback position
    pub async fn update_position(&self, channel_id: &str, position: chrono::Duration) {
        if let Some(mut state) = self.state.get_playback_state(channel_id).await {
            state.playback_position = position;
            state.last_updated = Utc::now();
            self.state.update_playback_state(state).await;
            
            self.state.broadcast(StateUpdate::PositionUpdated {
                channel_id: channel_id.to_string(),
                position,
            });
        }
    }
    
    /// Pause playback
    pub async fn pause_playback(&self, channel_id: &str) {
        if let Some(mut state) = self.state.get_playback_state(channel_id).await {
            state.is_playing = false;
            state.last_updated = Utc::now();
            self.state.update_playback_state(state).await;
            
            self.state.broadcast(StateUpdate::PlaybackPaused {
                channel_id: channel_id.to_string(),
            });
        }
    }
    
    /// Resume playback
    pub async fn resume_playback(&self, channel_id: &str) {
        if let Some(mut state) = self.state.get_playback_state(channel_id).await {
            state.is_playing = true;
            state.last_updated = Utc::now();
            self.state.update_playback_state(state).await;
            
            self.state.broadcast(StateUpdate::PlaybackResumed {
                channel_id: channel_id.to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[tokio::test]
    async fn test_shared_state_creation() {
        // Would need mock config and db for full test
        // This is a placeholder
    }
}
