/*******************************************************************************
 *  whatsOn v2.0
 *  TV Scheduler - Television broadcast station emulator
 ******************************************************************************/

use clap::Parser;
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use whatson::core::config::AppConfig;
use whatson::indexer::database::MediaDatabase;
use whatson::schedule_engine::executor::ScheduleExecutor;
use whatson::shared_state::SharedAppState;
use whatson::utils::logging::init_logging;

#[derive(Parser, Debug)]
#[command(name = "whatson")]
#[command(about = "TV Scheduler - Television broadcast station emulator")]
#[command(version = "2.0.0")]
struct Cli {
    /// Path to configuration file
    #[arg(short, long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Index media and exit (incremental: only new files are probed,
    /// vanished files are pruned)
    #[arg(long)]
    index_only: bool,

    /// With --index-only: re-probe every file, not just new ones (use after
    /// replacing media files in place)
    #[arg(long)]
    index_full: bool,

    /// Validate the configuration file and exit
    #[arg(long)]
    check_config: bool,

    /// Test how many transcodes this machine runs at once, keep the result
    /// beside the database, and exit. Takes the number of streams to test
    /// for; without one, `app.transcode.streams` from the configuration.
    /// Exits 1 when the machine cannot carry that number.
    #[arg(long, value_name = "STREAMS", num_args = 0..=1, default_missing_value = "0")]
    self_test: Option<u32>,

    /// Display schedule for a channel
    #[arg(long, value_name = "CHANNEL")]
    show_schedule: Option<String>,

    /// Log level (trace, debug, info, warn, error)
    #[arg(short, long, default_value = "info")]
    log_level: String,

    /// Start web server on specified port (0 to disable)
    #[arg(long, default_value = "3000")]
    web_port: u16,

    /// Directory containing the built web frontend (index.html, assets, wasm).
    /// Overrides autodetection — use for deployed installs where the WASM
    /// dist lives outside the build tree (e.g. /opt/whatson/current/web).
    #[arg(long, value_name = "DIR")]
    web_root: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // Make an explicit web-root visible to the server's dist autodetection.
    if let Some(root) = &cli.web_root {
        std::env::set_var("WHATSON_WEB_ROOT", root);
    }

    // Initialize logging
    init_logging(&cli.log_level);

    info!("whatsOn {} starting up...", whatson::BUILD_VERSION);

    // Load configuration
    let config_path = cli
        .config
        .unwrap_or_else(|| PathBuf::from("config/channels.yaml"));

    let config = if config_path.exists() {
        info!("Loading configuration from {:?}", config_path);
        AppConfig::load(&config_path).await?
    } else if cli.check_config {
        anyhow::bail!("Configuration file not found: {:?}", config_path);
    } else {
        warn!("No configuration file found at {:?}", config_path);
        warn!("Creating default configuration...");
        create_default_config(&config_path).await?;
        AppConfig::load(&config_path).await?
    };

    if cli.check_config {
        // Parsing already succeeded (strict: unknown keys and tabs rejected);
        // run the static lints and report.
        let warnings = check_config(&config);
        println!(
            "{}: OK — {} channel(s)",
            config_path.display(),
            config.channels.len()
        );
        for w in &warnings {
            println!("warning: {}", w);
        }
        if warnings.is_empty() {
            println!("No warnings.");
        }
        return Ok(());
    }

    info!("Loaded {} channels", config.channels.len());

    // Initialize database
    let db_path = config.app.resolved_database_path();
    if db_path.starts_with("~") {
        warn!(
            "database_path {:?} is in use as written: its directory exists under a directory named ~. \
             Set an absolute database_path and move that database to end this.",
            db_path
        );
    }
    let db = MediaDatabase::new(&db_path)
        .await
        .inspect_err(|e| tracing::error!("Cannot open database at {:?}: {}", db_path, e))?;
    info!("Database initialized at {:?}", db_path);

    // Check FFmpeg availability
    if whatson::utils::ffmpeg::check_ffmpeg_available() {
        if let Some(version) = whatson::utils::ffmpeg::get_ffmpeg_version() {
            info!("FFmpeg available: {}", version);
        }
    } else {
        warn!("FFmpeg/ffprobe not found in PATH. Media metadata extraction will fail.");
    }

    if let Some(asked) = cli.self_test {
        use whatson::web::capacity;
        let configured = config.app.transcode.as_ref().and_then(|t| t.streams);
        let wanted = match (asked, configured) {
            (0, Some(streams)) => streams,
            (0, None) => anyhow::bail!(
                "--self-test needs a number of streams, or app.transcode.streams in the configuration"
            ),
            (streams, _) => streams,
        };
        let asked = capacity::Asked::new(
            wanted,
            config.app.transcode.as_ref().and_then(|t| t.hardware_most),
        );
        println!(
            "Testing for {} transcoded stream(s), with up to {} on the hardware encoder at once. This takes up to a minute or two.",
            asked.streams, asked.hardware_most
        );
        let report = capacity::self_test(asked).await;
        println!("{}", report.summary);
        println!(
            "Slots: {} hardware, {} software, {} in all.",
            report.slots.hardware, report.slots.software, report.slots.total
        );
        if let Some(path) = capacity::report_file(&db_path) {
            capacity::save_report(&path, &report).await;
            println!("Result kept in {}", path.display());
        }
        db.close().await;
        if !report.enough {
            std::process::exit(1);
        }
        return Ok(());
    }

    if cli.index_only {
        info!("Running in index-only mode...");
        whatson::indexer::run::index_media(&config, &db, cli.index_full).await?;
        info!(
            "Indexing complete. Database has {} items.",
            db.count().await?
        );
        return Ok(());
    }

    if let Some(channel_id) = cli.show_schedule {
        info!("Displaying schedule for channel: {}", channel_id);
        display_schedule(&config, &db, &channel_id).await?;
        return Ok(());
    }

    // Create shared application state
    let mut state = SharedAppState::new(config.clone(), db.clone());
    state.config_path = Some(config_path.clone());

    // #324: encoder slots from the last self-test, or a self-test when the
    // configured number of streams has no result yet.
    whatson::web::capacity::start(&state).await;

    // #305: readings for the guide page, when weather is enabled.
    whatson::web::weather_api::spawn(config.app.weather.clone(), state.weather.clone());

    // #100: warm start — prime the media cache and restore persisted
    // schedules (fingerprint-checked) so a deploy/apply restart serves the
    // guide instantly instead of opening a bar-less regeneration window.
    // The backfill below still refreshes everything if the index changed.
    if let Err(e) = state.media().await {
        warn!("media cache prime failed: {}", e);
    }
    state.load_persisted_schedule_cache().await;

    // #115: bring back the queue that the last run saved, paused.
    state.load_persisted_queue().await;
    state.spawn_queue_saver();

    // #120: each client's own session and queue, kept the same way.
    whatson::web::sessions::load(&state).await;
    whatson::web::sessions::spawn_saver(&state);

    // Backfill the index in the background: an incremental scan probes only
    // files not yet in the DB (a no-op walk when nothing changed), then nudges
    // the executor so new media — e.g. a freshly configured channel's source
    // dir — appears without any manual index step or second restart.
    {
        let idx_config = config.clone();
        let idx_db = db.clone();
        let idx_state = state.clone();
        tokio::spawn(async move {
            match whatson::indexer::run::index_media(&idx_config, &idx_db, false).await {
                Ok(report) => {
                    if report.stored > 0 || report.pruned > 0 {
                        info!(
                            "Startup index: +{} new, -{} pruned — refreshing schedules",
                            report.stored, report.pruned
                        );
                        // #82: the backfill wrote the DB after any lazy cache
                        // load — reload before the executor regenerates.
                        if let Err(e) = idx_state.refresh_media_cache().await {
                            warn!("media cache refresh failed: {}", e);
                        }
                        idx_state.request_schedule_refresh();
                    }
                }
                Err(e) => warn!("Startup index failed: {}", e),
            }
        });
    }

    // Start web server if enabled
    let web_handle = if cli.web_port != 0 {
        info!("Starting web server on port {}...", cli.web_port);
        info!("Web interface: http://localhost:{}", cli.web_port);
        Some(whatson::web::spawn_server(state.clone(), cli.web_port).await?)
    } else {
        info!("Web server disabled.");
        None
    };

    // Start schedule executor with cancellation support
    let cancel = CancellationToken::new();
    let executor_handle = {
        let executor_state = state.clone();
        let cancel_clone = cancel.clone();
        tokio::spawn(async move {
            let mut executor = ScheduleExecutor::new(executor_state);
            executor.initialize().await;
            executor.run(cancel_clone).await;
        })
    };

    // Main application loop
    info!("Starting TV scheduler...");
    info!("whatsOn is running. Press Ctrl+C to exit.");

    // Wait for shutdown signal
    tokio::signal::ctrl_c().await?;
    info!("Shutting down...");

    // Stop executor gracefully, then abort web server
    cancel.cancel();
    let _ = executor_handle.await;
    if let Some(handle) = web_handle {
        handle.abort();
    }

    db.close().await;
    Ok(())
}

fn check_config(config: &AppConfig) -> Vec<String> {
    config.collect_warnings()
}

/// Create default configuration file
async fn create_default_config(path: &PathBuf) -> anyhow::Result<()> {
    use whatson::core::channel::{Channel, CommercialConfig, ScheduleTemplate};
    use whatson::core::config::ConfigBuilder;
    use whatson::core::time::TimingConfig;
    use whatson::core::types::ChannelId;
    // Create default channel
    let default_channel = Channel {
        id: ChannelId::new("default"),
        name: "Default Channel".to_string(),
        template: ScheduleTemplate::Marathon {
            block_duration: Some(chrono::Duration::minutes(30)),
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

    let config = ConfigBuilder::new().add_channel(default_channel).build();

    // Ensure directory exists
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    config.save(path).await?;
    info!("Created default configuration at {:?}", path);

    Ok(())
}

/// Display schedule for a channel
async fn display_schedule(
    config: &AppConfig,
    db: &MediaDatabase,
    channel_id: &str,
) -> anyhow::Result<()> {
    use whatson::schedule_engine::generator::ScheduleGenerator;

    let channel = config
        .channels
        .iter()
        .find(|c| c.id.0 == channel_id)
        .ok_or_else(|| anyhow::anyhow!("Channel not found: {}", channel_id))?;

    let media = db.get_all_media().await?;
    info!("Found {} items in media library", media.len());

    let generator = ScheduleGenerator::new(config.channels.clone(), media);
    let start = chrono::Utc::now();

    match generator.generate_day_schedule(&channel.id, start) {
        Ok(blocks) => {
            println!(
                "\nSchedule for {} (24 hours from {})",
                channel.name,
                start.format("%Y-%m-%d %H:%M")
            );
            println!("{:-<80}", "");

            for block in blocks {
                println!(
                    "{} - {} | {}",
                    block.start_time.format("%H:%M"),
                    block.end_time.format("%H:%M"),
                    block.primary_media.display_name()
                );
            }

            println!("{:-<80}\n", "");
        }
        Err(e) => {
            eprintln!("Failed to generate schedule: {}", e);
        }
    }

    Ok(())
}
