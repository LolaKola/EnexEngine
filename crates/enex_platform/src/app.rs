//! Игровой цикл на winit ApplicationHandler.
//! Пользователь движка реализует трейт App и передаёт его в run().

use crate::input::Input;
use crate::window::{EnexWindow, WindowConfig};
use enex_core::time::Time;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowAttributes;

/// Трейт приложения. Реализуешь его — получаешь готовый цикл.
pub trait App {
    /// Вызывается один раз после создания окна
    fn init(&mut self, window: &EnexWindow);

    /// Вызывается каждый кадр. delta — секунды с прошлого кадра., Возвращает true, если приложение хочет закрыться
    fn update(&mut self, delta: f32, input: &Input) -> bool;

    /// Вызывается при перерисовке (позже тут будет render)
    fn render(&mut self);

    /// Окно изменило размер. Реализация должна запомнить новый размер и выставить флаг.
    fn on_resize(&mut self, _width: u32, _height: u32) {}

    /// Вызывается при закрытии — освобождаем ресурсы
    fn shutdown(&mut self) {}
}

struct Runner<A: App> {
    app: A,
    cfg: WindowConfig,
    window: Option<EnexWindow>,
    input: Input,
    time: Time,
}

impl<A: App> ApplicationHandler for Runner<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // Создаём окно только один раз (resumed может прийти повторно на Android)
        if self.window.is_some() {
            return;
        }

        let attrs = WindowAttributes::default()
            .with_title(&self.cfg.title)
            .with_inner_size(winit::dpi::LogicalSize::new(
                self.cfg.width,
                self.cfg.height,
            ))
            .with_resizable(self.cfg.resizable);

        let raw = event_loop
            .create_window(attrs)
            .expect("Не удалось создать окно");
        let window = EnexWindow::new(raw, &self.cfg);

        self.app.init(&window);
        self.window = Some(window);
        self.time = Time::new();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                self.app.shutdown();
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                self.input
                    .on_key(event.physical_key, event.state == ElementState::Pressed);
            }
            WindowEvent::RedrawRequested => {
                // 1. Тикаем время
                self.time.tick();

                // 2. Логика игры
                if let Some(win) = &self.window {
                    // Если игра вернула true — корректно завершаемся
                    if self.app.update(self.time.delta(), &self.input) {
                        self.app.shutdown();
                        event_loop.exit();
                        return;
                    }
                    self.app.render();
                    win.request_redraw();
                }

                // 5. Сбрасываем "нажатия этого кадра"
                self.input.end_frame();
            }

            WindowEvent::MouseInput { button, state, .. } => {
                let down = state == ElementState::Pressed;
                let right = button == MouseButton::Right;
                self.input.on_mouse_button(right, down);
                // ПКМ включает обзор: захватываем курсор
                if right {
                    if let Some(win) = &self.window {
                        win.set_mouse_look(down);
                    }
                }
            }

            WindowEvent::Resized(size) => {
                // Сообщаем приложению новый размер; пересоздание swapchain
                // оно сделает само в начале следующего кадра
                self.app.on_resize(size.width, size.height);
            }
            _ => {}
        }
    }

    /// Android: при suspend окно и surface умирают.
    /// Освобождаем всё; при resume `resumed` создаст окно и вызовет init заново.
    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        enex_core::warn!("Suspended: освобождаем ресурсы окна");
        self.app.shutdown();
        self.window = None;
    }

    /// Сырые события устройств (не привязаны к окну). Отсюда берём движение мыши.
    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta } = event {
            self.input.on_mouse_motion(delta.0 as f32, delta.1 as f32);
        }
    }
}

/// Точка входа для Android. Вызывается из android_main (lib.rs игры).
#[cfg(target_os = "android")]
pub fn run_android<A: App + 'static>(
    app: A,
    cfg: WindowConfig,
    android_app: android_activity::AndroidApp,
) {
    use winit::platform::android::EventLoopBuilderExtAndroid;
    enex_core::init();
    // На Android event loop строится вокруг AndroidApp, а не сам по себе
    let event_loop = winit::event_loop::EventLoop::builder()
        .with_android_app(android_app)
        .build()
        .expect("Не удалось создать EventLoop");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut runner = Runner {
        app,
        cfg,
        window: None,
        input: Input::default(),
        time: Time::new(),
    };
    event_loop
        .run_app(&mut runner)
        .expect("Ошибка игрового цикла");
}

/// Точка входа. Вызывается из main() игры.
pub fn run<A: App + 'static>(app: A, cfg: WindowConfig) {
    enex_core::init();
    let event_loop = EventLoop::new().expect("Не удалось создать EventLoop");
    event_loop.set_control_flow(ControlFlow::Poll); // крутим цикл без ожидания

    let mut runner = Runner {
        app,
        cfg,
        window: None,
        input: Input::default(),
        time: Time::new(),
    };

    event_loop
        .run_app(&mut runner)
        .expect("Ошибка игрового цикла");
}
