/*******************************************************************************
 *  Web Handlers - Page handlers for web interface
 ******************************************************************************/

use askama_axum::IntoResponse;
use askama_axum::Template;
use axum::{
    extract::{Path, State},
    response::Html,
};

use crate::web::AppState;

/// Home page template
#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate {
    title: String,
    channels: Vec<ChannelInfo>,
}

#[derive(Debug)]
struct ChannelInfo {
    id: String,
    name: String,
}

/// TV Guide page template
#[derive(Template)]
#[template(path = "guide.html")]
struct GuideTemplate {
    title: String,
    channels: Vec<ChannelInfo>,
    is_demo: bool,
}

/// Channel view page template
#[derive(Template)]
#[template(path = "channel.html")]
struct ChannelTemplate {
    title: String,
    channel_id: String,
    channel_name: String,
    is_demo: bool,
}

/// Player view page template
#[derive(Template)]
#[template(path = "player.html")]
struct PlayerTemplate {
    title: String,
}

/// Configuration page template
#[derive(Template)]
#[template(path = "config.html")]
struct ConfigTemplate {
    title: String,
}

/// Home page handler
pub async fn index(State(state): State<AppState>) -> impl IntoResponse {
    let channels: Vec<ChannelInfo> = state
        .config
        .channels
        .iter()
        .map(|c| ChannelInfo {
            id: c.id.0.clone(),
            name: c.name.clone(),
        })
        .collect();

    let template = IndexTemplate {
        title: "whatsOn - TV Scheduler".to_string(),
        channels,
    };

    Html(
        template
            .render()
            .unwrap_or_else(|_| "Template error".to_string()),
    )
}

/// TV Guide page handler
pub async fn tv_guide(State(state): State<AppState>) -> impl IntoResponse {
    let channels: Vec<ChannelInfo> = state
        .config
        .channels
        .iter()
        .map(|c| ChannelInfo {
            id: c.id.0.clone(),
            name: c.name.clone(),
        })
        .collect();

    let template = GuideTemplate {
        title: "TV Guide - whatsOn".to_string(),
        channels,
        is_demo: state.is_demo,
    };

    Html(
        template
            .render()
            .unwrap_or_else(|_| "Template error".to_string()),
    )
}

/// Channel view handler
pub async fn channel_view(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
) -> impl IntoResponse {
    let channel = state.config.channels.iter().find(|c| c.id.0 == channel_id);

    match channel {
        Some(ch) => {
            let template = ChannelTemplate {
                title: format!("{} - whatsOn", ch.name),
                channel_id: ch.id.0.clone(),
                channel_name: ch.name.clone(),
                is_demo: state.is_demo,
            };
            Html(
                template
                    .render()
                    .unwrap_or_else(|_| "Template error".to_string()),
            )
        }
        None => Html("Channel not found".to_string()),
    }
}

/// Player view handler
pub async fn player_view() -> impl IntoResponse {
    let template = PlayerTemplate {
        title: "Player - whatsOn".to_string(),
    };

    Html(
        template
            .render()
            .unwrap_or_else(|_| "Template error".to_string()),
    )
}

/// Configuration view handler
pub async fn config_view() -> impl IntoResponse {
    let template = ConfigTemplate {
        title: "Configuration - whatsOn".to_string(),
    };

    Html(
        template
            .render()
            .unwrap_or_else(|_| "Template error".to_string()),
    )
}
