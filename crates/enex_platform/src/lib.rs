//! enex_platform — оконная платформа.
//! Здесь живут окно и события. Никакого Vulkan здесь нет.
//! Другие крейты получают отсюда Window + raw-window-handle для создания surface.

pub mod app;
pub mod input;
pub mod window;

pub use app::{App, run};
pub use window::WindowConfig;

#[cfg(target_os = "android")]
pub use app::run_android;
