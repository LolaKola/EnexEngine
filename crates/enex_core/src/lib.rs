//! enex_core — ядро Enex Engine.
//! Здесь живут базовые типы, логирование, время и ошибки.
//! Никаких окон, Vulkan и ECS здесь быть не должно — только чистая база.

// Подключаем наши модули (файлы создадим ниже)
pub mod error;
pub mod handle;
pub mod log;
pub mod time;

// Реэкспорт: чтобы снаружи можно было писать enex_core::Vec3, а не enex_core::math::glam::Vec3
pub use glam;

// Поднимаем макросы логов в корень: теперь работает enex_core::info!(...)
pub use tracing::{debug, error, info, trace, warn};

/// Версия ядра движка (берётся из Cargo.toml автоматически)
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Инициализация ядра. Вызывать один раз при старте приложения.
pub fn init() {
    log::init();
    tracing::info!("Enex Engine v{} — ядро инициализировано", ENGINE_VERSION);
}
