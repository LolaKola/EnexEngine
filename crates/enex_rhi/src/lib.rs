//! enex_rhi — Render Hardware Interface.
//! Это "контракт" рендера. Здесь НЕТ ни строчки Vulkan.
//! Благодаря этому позже можно добавить DX12/Metal, не трогая enex_render.

use enex_core::error::Result;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// Возможности железа. От них зависит, какие фичи движка включать.
#[derive(Debug, Clone, Default)]
pub struct DeviceCaps {
    pub api_version: u32,
    pub device_name: String,
    pub is_discrete: bool, // дискретная видеокарта (не встройка)
    /// Поддержка ray tracing (будущий RTX). Пока просто детектим.
    pub supports_ray_tracing: bool,
}

bitflags::bitflags! {
    /// Что умеем/хотим использовать. Задел на будущее.
    #[derive(Debug, Clone, Copy)]
    pub struct Features: u32 {
        const BINDLESS      = 1 << 0; // descriptor indexing — база для RTX
        const RAY_TRACING   = 1 << 1;
        const DYNAMIC_RENDER= 1 << 2; // Vulkan 1.3, без VkRenderPass
    }
}

/// Контекст рендера — то, что создаёт бэкенд при старте.
/// Пока минимальный: дальше добавим swapchain, буферы, пайплайны.
pub trait RenderContext {
    fn caps(&self) -> &DeviceCaps;
}

/// Точка входа бэкенда. Создаётся один раз при старте приложения.
pub trait Backend {
    type Context: RenderContext;

    /// window/display — абстрактные хэндлы окна. Никаких HWND здесь.
    fn create_context(
        window: &dyn HasWindowHandle,
        display: &dyn HasDisplayHandle,
        app_name: &str,
        validation: bool,
    ) -> Result<Self::Context>;
}
