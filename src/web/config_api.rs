/*******************************************************************************
 *  Config API - the in-GUI channel builder's backend
 *
 *  GET  /api/config               → current config as JSON
 *  POST /api/config/validate      → parse + lint a proposed config (no write)
 *  PUT  /api/config               → validate, back up, atomically write YAML
 *  POST /api/config/apply         → viewer-guarded restart (config changes
 *                                   only take effect at startup)
 *  POST /api/config/slug-preview  → how a slug resolves against the library
 *
 *  Edits round-trip through serde: fields the UI doesn't surface pass
 *  through untouched. The written YAML is re-parsed before the old file is
 *  replaced, so a config the server can't load back is unwriteable; the
 *  previous file is kept beside it as `<name>.bak`.
 *
 *  Applying exits the process cleanly after the reply; systemd's
 *  Restart=always brings it back with the new config. The restart honors
 *  the same no-active-viewers guard as deploys (`force` overrides).
 ******************************************************************************/

use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use serde::{Deserialize, Serialize};

use crate::core::config::AppConfig;
use crate::core::media::MediaSource;
use crate::web::AppState;

/// GET /api/config — the loaded configuration (JSON mirror of the YAML)
pub async fn get_config(State(state): State<AppState>) -> Json<AppConfig> {
    Json(state.config.clone())
}

/// What the Channel Builder edits (#316): the configuration in the file,
/// which is what the next restart loads.
#[derive(Serialize)]
pub struct SavedConfigResponse {
    pub config: AppConfig,
    /// The file differs from the configuration that is running, so a
    /// restart is still to come.
    pub pending_restart: bool,
}

/// Whether two configurations are the same. Compared as JSON values, whose
/// maps are sorted, so the order of keys never counts.
fn same_config(a: &AppConfig, b: &AppConfig) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// GET /api/config/saved — the configuration file as it is now, and whether
/// it differs from what runs. Without a readable file it answers with the
/// running configuration and nothing pending.
pub async fn get_saved_config(State(state): State<AppState>) -> Json<SavedConfigResponse> {
    let saved = match &state.config_path {
        Some(path) => AppConfig::load(path).await.ok(),
        None => None,
    };
    Json(match saved {
        Some(config) => SavedConfigResponse {
            pending_restart: !same_config(&config, &state.config),
            config,
        },
        None => SavedConfigResponse {
            config: state.config.clone(),
            pending_restart: false,
        },
    })
}

#[derive(Serialize)]
pub struct ValidateResponse {
    pub ok: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

fn validate(config: &AppConfig) -> ValidateResponse {
    let mut errors = Vec::new();
    // Structural must-haves beyond serde: at least one channel, ids non-empty
    if config.channels.is_empty() {
        errors.push("config has no channels".into());
    }
    for ch in &config.channels {
        if ch.id.0.trim().is_empty() {
            errors.push(format!("channel '{}' has an empty id", ch.name));
        }
        if ch.media_sources.is_empty() && config.media_paths.is_empty() {
            errors.push(format!(
                "channel '{}' has no media_sources (and no global media_paths)",
                ch.id.0
            ));
        }
    }
    // Round-trip check: the YAML we would write must re-parse
    match serde_yaml::to_string(config) {
        Ok(yaml) => {
            if let Err(e) = AppConfig::from_yaml_str(&yaml) {
                errors.push(format!("config does not round-trip to YAML: {}", e));
            }
        }
        Err(e) => errors.push(format!("config cannot be serialized: {}", e)),
    }
    ValidateResponse {
        ok: errors.is_empty(),
        errors,
        warnings: config.collect_warnings(),
    }
}

/// POST /api/config/validate — lint a proposed config without writing it
pub async fn validate_config(Json(proposed): Json<AppConfig>) -> Json<ValidateResponse> {
    Json(validate(&proposed))
}

#[derive(Serialize)]
pub struct SaveResponse {
    pub saved: bool,
    pub path: String,
    pub backup: Option<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    /// Reminder: a restart (apply) is required for the changes to take effect
    pub restart_required: bool,
}

/// PUT /api/config — validate and write the config file (atomic, backed up)
pub async fn put_config(
    State(state): State<AppState>,
    Json(proposed): Json<AppConfig>,
) -> Result<Json<SaveResponse>, StatusCode> {
    let Some(path) = state.config_path.clone() else {
        return Err(StatusCode::CONFLICT); // no file-backed config (demo mode)
    };

    let v = validate(&proposed);
    if !v.ok {
        return Ok(Json(SaveResponse {
            saved: false,
            path: path.to_string_lossy().into(),
            backup: None,
            warnings: v.warnings,
            errors: v.errors,
            restart_required: false,
        }));
    }

    let yaml = serde_yaml::to_string(&proposed).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let yaml = format!(
        "# Managed by the whatsOn channel builder — manual edits are preserved\n\
         # on load but reformatted on the next GUI save.\n{}",
        yaml
    );

    // Back up the current file, then write atomically (tmp + rename)
    let backup = path.with_extension("yaml.bak");
    let backup_str = if path.exists() {
        tokio::fs::copy(&path, &backup)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        // #55: the .bak survives exactly one further save — also keep a
        // timestamped snapshot (retained window) so any prior lineup is
        // recoverable from the server without external backups.
        if let Err(e) = snapshot_config(&path).await {
            tracing::warn!("config snapshot failed (save continues): {}", e);
        }
        Some(backup.to_string_lossy().to_string())
    } else {
        None
    };
    let tmp = path.with_extension("yaml.tmp");
    tokio::fs::write(&tmp, &yaml)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    tokio::fs::rename(&tmp, &path)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    Ok(Json(SaveResponse {
        saved: true,
        path: path.to_string_lossy().into(),
        backup: backup_str,
        warnings: v.warnings,
        errors: Vec::new(),
        restart_required: true,
    }))
}

/// #55: copy the outgoing config into `config-snapshots/` beside it,
/// named by UTC timestamp, keeping the newest `SNAPSHOT_KEEP` files.
const SNAPSHOT_KEEP: usize = 20;

async fn snapshot_config(path: &std::path::Path) -> std::io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let dir = parent.join("config-snapshots");
    tokio::fs::create_dir_all(&dir).await?;
    let ts = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    tokio::fs::copy(path, dir.join(format!("channels-{ts}.yaml"))).await?;

    // Retention: timestamp-named files sort lexicographically = by age.
    let mut snaps: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().is_some_and(|x| x == "yaml")
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("channels-"))
        })
        .collect();
    snaps.sort();
    while snaps.len() > SNAPSHOT_KEEP {
        let victim = snaps.remove(0);
        let _ = std::fs::remove_file(victim);
    }
    Ok(())
}

/// #55: download the live YAML exactly as stored (comments, .bak lineage
/// and all) — the builder's Export button.
pub async fn export_config(
    State(state): State<AppState>,
) -> Result<axum::response::Response, StatusCode> {
    use axum::response::IntoResponse;
    let Some(path) = state.config_path.clone() else {
        return Err(StatusCode::NOT_FOUND);
    };
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "application/yaml"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"channels.yaml\"",
            ),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct ApplyParams {
    /// Restart even with viewers streaming
    #[serde(default)]
    pub force: bool,
}

#[derive(Serialize)]
pub struct ApplyResponse {
    pub restarting: bool,
    pub active_streams: usize,
    pub message: String,
}

/// POST /api/config/apply — restart the service so the saved config loads.
/// Guarded by the active-viewer count (the same rule deploys follow);
/// `?force=true` overrides. Requires systemd `Restart=always`.
pub async fn apply_config(
    State(state): State<AppState>,
    Query(params): Query<ApplyParams>,
) -> Json<ApplyResponse> {
    let active = state.active_stream_count();
    if active > 0 && !params.force {
        return Json(ApplyResponse {
            restarting: false,
            active_streams: active,
            message: format!(
                "{} client stream(s) in flight — not restarting. Retry with force=true \
                 or wait for viewers to finish.",
                active
            ),
        });
    }
    tracing::info!("Config apply requested — restarting (systemd brings us back)");
    tokio::spawn(async {
        // Let the HTTP response flush first
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        std::process::exit(0);
    });
    Json(ApplyResponse {
        restarting: true,
        active_streams: active,
        message: "Restarting to load the new configuration.".into(),
    })
}

#[derive(Deserialize)]
pub struct SlugPreviewRequest {
    pub slug: String,
    /// The channel's media sources (paths + excludes as edited in the GUI)
    pub media_sources: Vec<MediaSource>,
}

#[derive(Serialize)]
pub struct SlugPreviewResponse {
    pub slug: String,
    /// Total files the slug resolves to at the best match rank
    pub files: usize,
    /// Match quality: "exact", "prefix", "contains", or "miss"
    pub rank: String,
    /// Distinct top-level directories the matches fall under (name, count) —
    /// more than one entry means the slug is ambiguous
    pub dirs: Vec<(String, usize)>,
}

/// POST /api/config/slug-preview — resolve a slug exactly like the schedule
/// generator would, against the CURRENT index and the proposed sources.
pub async fn slug_preview(
    State(state): State<AppState>,
    Json(req): Json<SlugPreviewRequest>,
) -> Result<Json<SlugPreviewResponse>, StatusCode> {
    // #82: served from the in-memory media cache, not a DB scan
    let media = state
        .media()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let (files, rank, dirs) = crate::schedule_engine::generator::preview_slug_matches(
        media.as_slice(),
        &req.media_sources,
        &req.slug,
    );
    Ok(Json(SlugPreviewResponse {
        slug: req.slug,
        files,
        rank,
        dirs,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexer::database::MediaDatabase;
    use crate::shared_state::SharedAppState;

    const YAML: &str = r#"
channels:
  - id: "some-channel"
    name: "Some Channel"
    template:
      type: marathon
      block_duration: "auto"
      order: listed
    media_sources:
      - path: "/media/shows"
"#;

    #[test]
    fn test_same_config_ignores_how_the_yaml_is_written() {
        // #316: a save rewrites the file, so only content may count.
        let a = AppConfig::from_yaml_str(YAML).unwrap();
        let rewritten = serde_yaml::to_string(&a).unwrap();
        let b = AppConfig::from_yaml_str(&rewritten).unwrap();
        assert!(same_config(&a, &b));

        let mut renamed = b.clone();
        renamed.channels[0].name = "Another Name".into();
        assert!(!same_config(&a, &renamed));
    }

    #[tokio::test]
    async fn test_saved_config_reports_a_pending_restart() {
        let dir = std::env::temp_dir().join(format!("whatson-saved-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("channels.yaml");
        std::fs::write(&path, YAML).unwrap();

        let running = AppConfig::from_yaml_str(YAML).unwrap();
        let db = MediaDatabase::new_in_memory().await.unwrap();
        let mut state = SharedAppState::new(running.clone(), db);
        state.config_path = Some(path.clone());

        // File and running configuration agree: nothing is pending.
        let Json(answer) = get_saved_config(State(state.clone())).await;
        assert!(!answer.pending_restart);

        // A save changes the file. The server still runs the old values, and
        // the answer is the file.
        let mut edited = running.clone();
        edited.channels[0].name = "Saved Name".into();
        std::fs::write(&path, serde_yaml::to_string(&edited).unwrap()).unwrap();
        let Json(answer) = get_saved_config(State(state.clone())).await;
        assert!(answer.pending_restart);
        assert_eq!(answer.config.channels[0].name, "Saved Name");

        // No readable file: the running configuration, nothing pending.
        std::fs::remove_file(&path).unwrap();
        let Json(answer) = get_saved_config(State(state)).await;
        assert!(!answer.pending_restart);
        assert_eq!(answer.config.channels[0].name, "Some Channel");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
