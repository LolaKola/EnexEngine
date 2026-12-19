//! Обёртка над winit::window::Window + конфиг окна.

use winit::window::Window;

pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub resizable: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "Enex Engine".into(),
            width: 1280,
            height: 720,
            resizable: true,
        }
    }
}

// Пробрасываем хэндлы окна наружу — они нужны для создания Vulkan surface.
// Важно: наружу отдаём raw-window-handle, а не типы winit.
impl raw_window_handle::HasWindowHandle for EnexWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        self.raw.window_handle()
    }
}
impl raw_window_handle::HasDisplayHandle for EnexWindow {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        self.raw.display_handle()
    }
}

/// Наша обёртка. Позже добавим сюда курсор, fullscreen и т.д.
pub struct EnexWindow {
    pub raw: Window, // наружу отдаём для Vulkan surface
}

impl EnexWindow {
    pub fn new(raw: Window, _cfg: &WindowConfig) -> Self {
        Self { raw }
    }

    pub fn size(&self) -> (u32, u32) {
        let s = self.raw.inner_size();
        (s.width.max(1), s.height.max(1)) // защита от нуля при сворачивании
    }

    /// Просим систему перерисовать окно
    pub fn request_redraw(&self) {
        self.raw.request_redraw();
    }
}

impl EnexWindow {
    /// Включить/выключить режим обзора: захватываем и прячем курсор.
    /// Locked — курсор бесконечный; если недоступен, пробуем Confined.
    pub fn set_mouse_look(&self, on: bool) {
        if on {
            let _ = self
                .raw
                .set_cursor_grab(winit::window::CursorGrabMode::Locked)
                .or_else(|_| {
                    self.raw
                        .set_cursor_grab(winit::window::CursorGrabMode::Confined)
                });
            self.raw.set_cursor_visible(false);
        } else {
            let _ = self
                .raw
                .set_cursor_grab(winit::window::CursorGrabMode::None);
            self.raw.set_cursor_visible(true);
        }
    }
}
