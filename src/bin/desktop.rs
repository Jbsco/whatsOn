/*******************************************************************************
 * Desktop entry point for whatsOn
 *
 * Launches both the Dioxus desktop app AND the Axum web server
 * so web users can also connect to the desktop instance
 ******************************************************************************/

use std::path::PathBuf;
use tokio_util::sync::CancellationToken;
use whatson::frontend::{launch_app_with_config, AppConfig};

fn main() {
    // Parse CLI arguments
    let args: Vec<String> = std::env::args().collect();

    let config_path = args
        .windows(2)
        .find(|w| w[0] == "--config" || w[0] == "-c")
        .map(|w| PathBuf::from(&w[1]));

    let web_port = args
        .windows(2)
        .find(|w| w[0] == "--web-port")
        .and_then(|w| w[1].parse::<u16>().ok())
        .unwrap_or(3000);

    // Client-of-central: with a server URL the UI talks to that central server
    // over HTTP (the same API the browser client uses) and NO server is bundled.
    // Without it, the desktop runs the bundled server (standalone) — handy for
    // local development.
    let server_url = args
        .windows(2)
        .find(|w| w[0] == "--server-url")
        .map(|w| w[1].clone());

    let frontend_config = AppConfig {
        config_path: config_path.clone(),
        web_port,
        server_url: server_url.clone(),
    };

    // The tokio runtime is built manually and only ENTERED on the main
    // thread (no enclosing block_on): Dioxus polls component futures on the
    // GTK main thread, and inside block_on those polls carry tokio's
    // cooperative budget — an exhausted budget makes any tokio leaf future
    // (timer, DNS, socket) return Pending and self-wake, and the immediate
    // re-poll loop pins the UI thread (frozen UI, audio alive).
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");

    if let Some(url) = &server_url {
        println!("whatsOn Desktop v2.0 — client of {}", url);
        let _guard = rt.enter();
        launch_app_with_config(frontend_config);
        rt.shutdown_timeout(std::time::Duration::from_secs(2));
        return;
    }

    println!(
        "whatsOn Desktop v2.0 — standalone (bundled server on port {})",
        web_port
    );
    if let Some(ref path) = config_path {
        println!("Config: {:?}", path);
    }

    // Cancellation token for graceful executor shutdown
    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();

    // Start the bundled web server on the runtime
    let web_handle = rt.spawn(async move {
        if let Err(e) = start_web_server(config_path, web_port, cancel_clone).await {
            eprintln!("Web server error: {}", e);
        }
    });

    // Launch the Dioxus desktop app (main thread, runtime entered — not block_on)
    let _guard = rt.enter();
    launch_app_with_config(frontend_config);

    // Shutdown: cancel executor, then abort web server
    cancel.cancel();
    web_handle.abort();
    drop(_guard);
    rt.shutdown_timeout(std::time::Duration::from_secs(2));
}

/// Start the Axum web server for browser users
async fn start_web_server(
    config_path: Option<PathBuf>,
    web_port: u16,
    cancel: CancellationToken,
) -> anyhow::Result<()> {
    use whatson::core::config::AppConfig as CoreConfig;
    use whatson::indexer::database::MediaDatabase;
    use whatson::schedule_engine::executor::ScheduleExecutor;
    use whatson::shared_state::SharedAppState;

    let path = config_path.unwrap_or_else(|| PathBuf::from("config/channels.yaml"));
    let config = if path.exists() {
        CoreConfig::load(&path).await?
    } else {
        println!("Warning: Config not found at {:?}, using defaults", path);
        use chrono::Duration;
        use whatson::core::channel::{Channel, CommercialConfig, ScheduleTemplate};
        use whatson::core::time::TimingConfig;
        use whatson::core::types::ChannelId;

        let default_channel = Channel {
            id: ChannelId::new("default"),
            name: "Default Channel".to_string(),
            template: ScheduleTemplate::Marathon {
                block_duration: Some(Duration::minutes(30)),
                order: Default::default(),
            },
            media_sources: vec![],
            commercial_config: CommercialConfig::default(),
            timing: TimingConfig::default(),
            mature: false,
            audio_language: None,
            subtitle_language: None,
            transcode_resolution: None,
        };

        CoreConfig::default_with_channels(vec![default_channel])
    };

    let db = MediaDatabase::new(&config.app.database_path).await?;

    let state = SharedAppState::new(config, db);

    // Start schedule executor (generates schedules and tracks playback position)
    let executor_state = state.clone();
    tokio::spawn(async move {
        let mut executor = ScheduleExecutor::new(executor_state);
        executor.initialize().await;
        executor.run(cancel).await;
    });

    println!("Starting web server on port {}...", web_port);
    let _ = whatson::web::spawn_server(state, web_port).await;

    Ok(())
}
