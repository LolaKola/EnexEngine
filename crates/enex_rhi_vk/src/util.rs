//! Общие мелкие помощники для Vulkan-бэкенда.

use ash::vk;
use enex_core::error::EnexError;

/// Превращаем код ошибки Vulkan в нашу ошибку движка
pub fn vk_err(e: vk::Result) -> EnexError {
    EnexError::Render(format!("Vulkan error: {e:?}"))
}

/// Красивая версия: 1.4.363 вместо сырого u32
pub fn version_string(v: u32) -> String {
    format!(
        "{}.{}.{}",
        vk::api_version_major(v),
        vk::api_version_minor(v),
        vk::api_version_patch(v)
    )
}

/// Ошибка получения хэндла окна → ошибка платформенного слоя.
/// Держим это здесь, а не в enex_core — ядро не должно знать про окна.
pub fn handle_err(e: raw_window_handle::HandleError) -> EnexError {
    EnexError::Platform(format!("Не удалось получить хэндл окна: {e}"))
}
