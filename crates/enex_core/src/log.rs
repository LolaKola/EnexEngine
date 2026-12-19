//! Логирование через tracing.
//! На ПК — в консоль, на Android — в logcat через tracing-android.

/// Инициализация лога для десктопа
#[cfg(not(target_os = "android"))]
pub fn init() {
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = fmt().with_env_filter(filter).with_target(true).try_init();
}

/// Инициализация лога для Android: все события уходят в logcat с тегом EnexEngine
#[cfg(target_os = "android")]
pub fn init() {
    use tracing_subscriber::prelude::*;
    tracing_subscriber::registry()
        .with(tracing_android::layer("EnexEngine").expect("Не удалось создать logcat layer"))
        .init();
}

// Реэкспорт макросов
pub use tracing::{debug, error, info, trace, warn};
