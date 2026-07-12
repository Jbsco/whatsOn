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

    info!("whatsOn v2.0 starting up...");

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
    let db = MediaDatabase::new(&config.app.database_path).await?;
    info!("Database initialized at {:?}", config.app.database_path);

    // Check FFmpeg availability
    if whatson::utils::ffmpeg::check_ffmpeg_available() {
        if let Some(version) = whatson::utils::ffmpeg::get_ffmpeg_version() {
            info!("FFmpeg available: {}", version);
        }
    } else {
        warn!("FFmpeg/ffprobe not found in PATH. Media metadata extraction will fail.");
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
    let state = SharedAppState::new(config.clone(), db.clone());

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

/// Static configuration lints: conditions that parse fine but won't behave
/// the way the config author probably intended. Returns human-readable warnings.
fn check_config(config: &AppConfig) -> Vec<String> {
    use std::collections::HashSet;
    use whatson::core::channel::ScheduleTemplate;

    let mut warnings = Vec::new();
    let mut seen_ids: HashSet<&str> = HashSet::new();

    for channel in &config.channels {
        let id = channel.id.0.as_str();
        if !seen_ids.insert(id) {
            warnings.push(format!("duplicate channel id '{}'", id));
        }

        if channel.media_sources.is_empty() {
            warnings.push(format!("channel '{}': no media_sources configured", id));
        }
        for source in &channel.media_sources {
            if !source.path.exists() {
                warnings.push(format!(
                    "channel '{}': media source {:?} does not exist on this host",
                    id, source.path
                ));
            }
        }

        // Commercial pools: bumps play between programs on auto-duration
        // channels. Fixed-grid gap-filling (timed breaks) is not implemented.
        if !channel.commercial_config.pools.is_empty() {
            if channel.block_duration().is_some() {
                warnings.push(format!(
                    "channel '{}': commercial pools only take effect with \
                     block_duration: \"auto\" (sequential scheduling) — fixed-grid \
                     break insertion is not implemented; pools are ignored and \
                     short episodes leave dead air",
                    id
                ));
            }
            for pool in &channel.commercial_config.pools {
                if !pool.path.exists() {
                    warnings.push(format!(
                        "channel '{}': commercial pool {:?} does not exist on this host",
                        id, pool.path
                    ));
                }
            }
        }

        if let ScheduleTemplate::Serialized {
            block_duration,
            schedule,
            ..
        } = &channel.template
        {
            if schedule.is_empty() {
                warnings.push(format!("channel '{}': serialized schedule has no days", id));
            }
            for (day, entries) in schedule {
                if entries.is_empty() {
                    warnings.push(format!(
                        "channel '{}': {:?} has an empty slot list",
                        id, day
                    ));
                } else if let Some(block) = block_duration {
                    let slots_per_day = (86_400 / block.num_seconds().max(30)) as usize;
                    if entries.len() < slots_per_day {
                        warnings.push(format!(
                            "channel '{}': {:?} fills {} of {} slots — remaining slots wrap \
                             back to the start of the day's list",
                            id,
                            day,
                            entries.len(),
                            slots_per_day
                        ));
                    }
                }
            }
        }
    }

    warnings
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
        },
        media_sources: vec![],
        commercial_config: CommercialConfig::default(),
        timing: TimingConfig::default(),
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
