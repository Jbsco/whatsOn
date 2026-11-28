/*******************************************************************************
 * Desktop entry point for whatsOn
 *
 * Launches both the Dioxus desktop app AND the Axum web server
 * so web users can also connect to the desktop instance
 ******************************************************************************/
// #174: GUI subsystem on Windows — a console-subsystem binary opens a
// terminal window alongside the app when launched from Explorer or the
// Start Menu. main() re-attaches to a parent console so terminal launches
// still print (--help, diagnostics).
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;
use tokio_util::sync::CancellationToken;
use whatson::frontend::{launch_app_with_config, AppConfig};

const USAGE: &str = "\
whatson-desktop — whatsOn native client

USAGE:
    whatson-desktop [OPTIONS]

OPTIONS:
    --server-url <URL>   Run as a client of this central whatsOn server
                         (no bundled server). Without it, a bundled server
                         runs locally (standalone; for development).
    --config, -c <PATH>  Config file for the bundled server
    --web-port <PORT>    Bundled server port (default 3000)
    -h, --help           Print this help and exit
";

/// #153: on Windows an in-place self-update renames the running exe to a
/// unique `whatson-desktop.exe.<id>.old` (a locked image cannot be deleted).
/// The restarted client sweeps those leftovers here, so nothing lingers past
/// the relaunch; the installer also sweeps as a fallback.
#[cfg(windows)]
fn sweep_update_leftovers() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else { return };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("whatson-desktop.exe.") && name.ends_with(".old") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    // The bundled mpv gets the same swap treatment from the installer.
    if let Ok(rd) = std::fs::read_dir(dir.join("mpv")) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("mpv.exe.") && name.ends_with(".old") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

fn main() {
    // #174: the GUI subsystem starts with no console. When launched from a
    // terminal, attach to the parent's so --help and diagnostics print;
    // launched from Explorer there is no parent console and this no-ops.
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(pid: u32) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    #[cfg(windows)]
    sweep_update_leftovers();
    // Explicit argument parsing: --help prints usage and exits, and unknown
    // flags are rejected — launching a GUI (with a bundled server) on a typo
    // was how a mistyped --server-url turned into an empty standalone window.
    let mut config_path: Option<PathBuf> = None;
    let mut web_port: u16 = 3000;
    let mut server_url: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return;
            }
            "--config" | "-c" => match args.next() {
                Some(v) => config_path = Some(PathBuf::from(v)),
                None => {
                    eprintln!("error: {arg} requires a value\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--web-port" => match args.next().and_then(|v| v.parse::<u16>().ok()) {
                Some(v) => web_port = v,
                None => {
                    eprintln!("error: --web-port requires a port number\n{USAGE}");
                    std::process::exit(2);
                }
            },
            "--server-url" => match args.next() {
                Some(v) => server_url = Some(v),
                None => {
                    eprintln!("error: --server-url requires a URL\n{USAGE}");
                    std::process::exit(2);
                }
            },
            other => {
                eprintln!("error: unknown argument {other:?}\n{USAGE}");
                std::process::exit(2);
            }
        }
    }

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
        println!("whatsOn Desktop - client of {}", url);
        let _guard = rt.enter();
        launch_app_with_config(frontend_config);
        drop(_guard);
        // Pure client: nothing on the runtime needs a graceful drain, so
        // shut down immediately instead of holding the close for seconds.
        rt.shutdown_background();
        return;
    }

    println!(
        "whatsOn Desktop - standalone (bundled server on port {})",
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

    let db = MediaDatabase::new(config.app.resolved_database_path()).await?;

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
