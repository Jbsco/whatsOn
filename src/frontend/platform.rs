//! Platform-specific utilities for cross-target compatibility

/// Async sleep that works on both native (tokio) and WASM (gloo-timers)
pub async fn sleep_millis(ms: u64) {
    #[cfg(not(target_arch = "wasm32"))]
    tokio::time::sleep(tokio::time::Duration::from_millis(ms)).await;

    #[cfg(target_arch = "wasm32")]
    gloo_timers::future::sleep(std::time::Duration::from_millis(ms)).await;
}

pub async fn sleep_secs(secs: u64) {
    #[cfg(not(target_arch = "wasm32"))]
    tokio::time::sleep(tokio::time::Duration::from_secs(secs)).await;

    #[cfg(target_arch = "wasm32")]
    gloo_timers::future::sleep(std::time::Duration::from_millis(secs * 1000)).await;
}
