//! Platform-specific utilities for cross-target compatibility

/// Async sleep that works on both native (tokio) and WASM (gloo-timers)
pub async fn sleep_millis(ms: u64) {
    // unconstrained: exempt from tokio's cooperative budget. Dioxus polls
    // component futures on the main thread outside tokio's task harness, so
    // the budget never resets there — an exhausted budget makes the sleep
    // return Pending and immediately self-wake, and the re-poll loop pins the
    // main thread (the UI-freeze-with-live-audio class).
    #[cfg(not(target_arch = "wasm32"))]
    tokio::task::unconstrained(tokio::time::sleep(tokio::time::Duration::from_millis(ms))).await;

    #[cfg(target_arch = "wasm32")]
    gloo_timers::future::sleep(std::time::Duration::from_millis(ms)).await;
}

pub async fn sleep_secs(secs: u64) {
    // unconstrained: see sleep_millis.
    #[cfg(not(target_arch = "wasm32"))]
    tokio::task::unconstrained(tokio::time::sleep(tokio::time::Duration::from_secs(secs))).await;

    #[cfg(target_arch = "wasm32")]
    gloo_timers::future::sleep(std::time::Duration::from_millis(secs * 1000)).await;
}
