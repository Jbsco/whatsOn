/*******************************************************************************
 *  whatsOn v2.0
 *  TV Scheduler - Television broadcast station emulator
 ******************************************************************************/

use clap::Parser;
use std::path::PathBuf;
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

    /// Index media and exit
    #[arg(long)]
    index_only: bool,

    /// Display schedule for a channel
    #[arg(long, value_name = "CHANNEL")]
    show_schedule: Option<String>,

    /// Log level (trace, debug, info, warn, error)
    #[arg(short, long, default_value = "info")]
    log_level: String,

    /// Start web server on specified port (0 to disable)
    #[arg(long, default_value = "8080")]
    web_port: u16,

    /// Run in demo mode with mock data (no config needed)
    #[arg(long)]
    demo: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // Initialize logging
    init_logging(&cli.log_level);

    info!("whatsOn v2.0 starting up...");

    // Handle demo mode
    let (config, db) = if cli.demo {
        info!("🎬 Running in DEMO mode with mock data");
        info!("    Web interface will show sample channels");
        info!("    No configuration or media files needed!");

        let config = whatson::demo::create_demo_config();

        // For demo mode, use in-memory database (simpler, no file permission issues)
        let db = MediaDatabase::new_in_memory().await?;

        // Insert demo media
        for media in whatson::demo::create_demo_media() {
            db.upsert_media(&media).await?;
        }

        (config, db)
    } else {
        // Normal mode with config file
        let config_path = cli
            .config
            .unwrap_or_else(|| PathBuf::from("config/channels.yaml"));

        // Load configuration
        let config = if config_path.exists() {
            info!("Loading configuration from {:?}", config_path);
            AppConfig::load(&config_path).await?
        } else {
            warn!("No configuration file found at {:?}", config_path);
            warn!("Creating default configuration...");
            create_default_config(&config_path).await?;
            AppConfig::load(&config_path).await?
        };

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

        (config, db)
    };

    if cli.index_only {
        info!("Running in index-only mode...");
        index_all_channels(&config, &db).await?;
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
    let state = SharedAppState::new(config.clone(), db.clone(), cli.demo);

    // Start web server if enabled
    let web_handle = if cli.web_port != 0 {
        info!("Starting web server on port {}...", cli.web_port);
        info!("Web interface: http://localhost:{}", cli.web_port);
        Some(whatson::web::spawn_server(state.clone(), cli.web_port).await?)
    } else {
        info!("Web server disabled.");
        None
    };

    // Start schedule executor
    let executor_handle = {
        let executor_state = state.clone();
        tokio::spawn(async move {
            let mut executor = ScheduleExecutor::new(executor_state);
            executor.initialize().await;
            executor.run().await;
        })
    };

    // Main application loop
    info!("Starting TV scheduler...");
    info!("whatsOn is running. Press Ctrl+C to exit.");

    // Wait for shutdown signal
    tokio::signal::ctrl_c().await?;
    info!("Shutting down...");

    // Stop executor and web server
    executor_handle.abort();
    if let Some(handle) = web_handle {
        handle.abort();
    }

    db.close().await;
    Ok(())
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
            block_duration: chrono::Duration::minutes(30),
        },
        media_sources: vec![],
        commercial_config: CommercialConfig::default(),
        timing: TimingConfig::default(),
        audio_language: None,
        subtitle_language: None,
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

/// Index media for all channels
async fn index_all_channels(config: &AppConfig, db: &MediaDatabase) -> anyhow::Result<()> {
    use whatson::core::media::MediaItem;
    use whatson::core::types::MediaId;
    use whatson::indexer::metadata::MetadataExtractor;
    use whatson::indexer::scanner::MediaScanner;

    info!("Starting media indexing...");

    for channel in &config.channels {
        info!("Indexing channel: {}", channel.name);

        for source in &channel.media_sources {
            let files = MediaScanner::scan_source(source)?;
            info!("Found {} files in {:?}", files.len(), source.path);

            for file in files {
                match MetadataExtractor::extract_metadata(&file.path).await {
                    Ok((duration, metadata)) => {
                        let media_type =
                            whatson::indexer::scanner::MediaScanner::get_media_type(&file.path)
                                .unwrap_or(whatson::core::types::MediaType::Video);

                        let mut item = MediaItem::new(
                            MediaId::generate(),
                            file.path.clone(),
                            duration,
                            media_type,
                        );
                        item.metadata = metadata;

                        if let Err(e) = db.upsert_media(&item).await {
                            warn!("Failed to store media: {}", e);
                        }
                    }
                    Err(e) => {
                        warn!("Failed to extract metadata for {:?}: {}", file.path, e);
                    }
                }
            }
        }
    }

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
