//! Ввод: клавиатура и мышь.
//! Храним состояние клавиш, накопленное движение мыши и кнопки.

use std::collections::HashSet;
use winit::keyboard::{KeyCode, PhysicalKey};

#[derive(Default)]
pub struct Input {
    pressed: HashSet<KeyCode>,      // что зажато прямо сейчас
    just_pressed: HashSet<KeyCode>, // что нажали в этом кадре
    mouse_delta: (f32, f32),        // накопленное движение мыши за кадр
    right_down: bool,               // зажата ли ПКМ (режим обзора)
}

impl Input {
    pub fn on_key(&mut self, key: PhysicalKey, is_pressed: bool) {
        if let PhysicalKey::Code(code) = key {
            if is_pressed {
                if !self.pressed.contains(&code) {
                    self.just_pressed.insert(code);
                }
                self.pressed.insert(code);
            } else {
                self.pressed.remove(&code);
            }
        }
    }

    /// Сырое движение мыши (device event), накапливаем до конца кадра
    pub fn on_mouse_motion(&mut self, dx: f32, dy: f32) {
        self.mouse_delta.0 += dx;
        self.mouse_delta.1 += dy;
    }

    /// Кнопки мыши. Сейчас интересуемся только ПКМ
    pub fn on_mouse_button(&mut self, right: bool, down: bool) {
        if right {
            self.right_down = down;
        }
    }

    pub fn is_down(&self, code: KeyCode) -> bool {
        self.pressed.contains(&code)
    }
    pub fn just_pressed(&self, code: KeyCode) -> bool {
        self.just_pressed.contains(&code)
    }
    pub fn mouse_delta(&self) -> (f32, f32) {
        self.mouse_delta
    }
    pub fn is_right_down(&self) -> bool {
        self.right_down
    }

    /// Конец кадра: сбрасываем "нажатия" и движение мыши
    pub fn end_frame(&mut self) {
        self.just_pressed.clear();
        self.mouse_delta = (0.0, 0.0);
    }
}
