//! Одноразовая утилита: создаёт тестовую текстуру-шахматку.
//! Запуск: cargo run -p gen_assets

use image::{ImageBuffer, Rgba};

fn main() {
    let size = 256u32;
    let cell = 32u32;
    let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(size, size);

    for y in 0..size {
        for x in 0..size {
            let checker = ((x / cell) + (y / cell)).is_multiple_of(2);
            let base = if checker { 200u8 } else { 60u8 };
            // Диагональный градиент: по нему хорошо видно работу мипмапов
            let g = ((x + y) as f32 / (2 * size) as f32 * 55.0) as u8;
            img.put_pixel(x, y, Rgba([base + g, base, 255 - base, 255]));
        }
    }

    std::fs::create_dir_all("assets/textures").expect("не создать папку");
    img.save("assets/textures/checker.png")
        .expect("не сохранить PNG");
    println!("Создано: assets/textures/checker.png");
}
