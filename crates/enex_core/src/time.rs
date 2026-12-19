//! Время и игровой цикл.
//! delta_time — сколько секунд прошло с прошлого кадра.
//! fixed_delta — фиксированный шаг для физики (например 1/60 сек).

use std::time::Instant;

pub struct Time {
    start: Instant,      // момент запуска движка
    last_frame: Instant, // момент прошлого кадра
    delta: f32,          // длительность прошлого кадра в секундах
    frame_count: u64,    // счётчик кадров
}

impl Time {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            start: now,
            last_frame: now,
            delta: 0.0,
            frame_count: 0,
        }
    }

    /// Вызывать ровно один раз в начале каждого кадра
    pub fn tick(&mut self) {
        let now = Instant::now();
        // clamp: если был фриз/брейкпоинт, не даём физике сойти с ума
        self.delta = (now - self.last_frame).as_secs_f32().min(0.25);
        self.last_frame = now;
        self.frame_count += 1;
    }

    pub fn delta(&self) -> f32 {
        self.delta
    }
    pub fn total(&self) -> f32 {
        (Instant::now() - self.start).as_secs_f32()
    }
    pub fn frame(&self) -> u64 {
        self.frame_count
    }
}

impl Default for Time {
    fn default() -> Self {
        Self::new()
    }
}
