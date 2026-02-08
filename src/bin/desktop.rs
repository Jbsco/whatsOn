/*******************************************************************************
 * Desktop entry point for whatsOn Dioxus frontend
 ******************************************************************************/

use std::path::PathBuf;
use whatson::frontend::{launch_app_with_config, AppConfig};

fn main() {
    // Parse CLI arguments
    let args: Vec<String> = std::env::args().collect();

    // Extract config path
    let config_path = args
        .windows(2)
        .find(|w| w[0] == "--config" || w[0] == "-c")
        .map(|w| PathBuf::from(&w[1]));

    // Extract web port
    let web_port = args
        .windows(2)
        .find(|w| w[0] == "--web-port")
        .and_then(|w| w[1].parse::<u16>().ok())
        .unwrap_or(8080);

    // Extract demo mode
    let demo_mode = args.contains(&"--demo".to_string());

    println!("whatsOn Desktop v2.0");
    if let Some(ref path) = config_path {
        println!("Config: {:?}", path);
    }
    println!("Web port: {}", web_port);
    if demo_mode {
        println!("Demo mode: enabled");
    }

    // Create config
    let config = AppConfig {
        config_path,
        web_port,
        demo_mode,
    };

    // Launch the Dioxus app with config
    launch_app_with_config(config);
}
