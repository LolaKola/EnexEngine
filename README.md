# Enex Engine

**Enex Engine** — это экспериментальный игровой движок на Rust, ориентированный на высокую производительность и кроссплатформенность (Windows/Linux/Android). Использует современный Vulkan API через `ash` без тяжелых оберток.

## 🚀 Особенности

- **Чистый Vulkan**: Прямая работа с API через `ash`, использование Dynamic Rendering (Vulkan 1.3).
- **Кроссплатформенность**: Единая кодовая база для Desktop (winit) и Android (NativeActivity).
- **Render Graph**: Абстрактный граф рендеринга (`enex_render`) с автоматическим планированием барьеров памяти.
- **Bindless Textures**: Поддержка массивов текстур через descriptor indexing.
- **GPU Allocator**: Эффективное управление памятью через `gpu-allocator`.
- **Модульная архитектура**: Разделение на Core, Platform, RHI (interface), RHI-VK (implementation), Render, Assets.

## 📦 Структура проекта

- `crates/enex_core`: Ядро (логирование, время, хэндлы ресурсов, ошибки).
- `crates/enex_platform`: Окна и ввод (winit).
- `crates/enex_editor`: Редактор сцен (egui + Vulkan), Hierarchy и Inspector.
- `crates/enex_rhi`: Абстрактный интерфейс рендера (Hardware Interface).
- `crates/enex_rhi_vk`: Реализация RHI на Vulkan.
- `crates/enex_render`: Логика Render Graph (не зависит от API).
- `crates/enex_shaders`: Компиляция GLSL в SPIR-V во время сборки.
- `games/sandbox`: Тестовая сцена (куб с текстурами, камера, освещение).

## 🛠️ Требования

- **Rust**: Последний stable (`rustup update`).
- **Vulkan SDK**: Необходим для компиляции шейдеров (`glslc`) и validation layers.
    - Установите [LunarG Vulkan SDK](https://vulkan.lunarg.com/).
    - Убедитесь, что переменная окружения `VULKAN_SDK` установлена.
- **Android NDK** (опционально): Для сборки под Android (версия 27+ рекомендуется).

## ▶️ Как запустить

### Desktop (Windows/Linux)

1. Клонируйте репозиторий:
   
   ```bash
   git clone https://github.com/Lola_Kola_555/EnexEngine.git
   cd EnexEngine
   ```

2. Запустите редактор Enex Engine:
   
   ```bash
   cargo run -p enex_editor --bin enex-editor
   ```

   В редакторе доступны панели Hierarchy и Inspector: можно создавать объекты, выбирать их и редактировать Name и Transform. Центральная Scene Viewport пока является рабочей областью-заглушкой; отрисовка сцены будет подключена следующим этапом.

3. Запустите Vulkan-песочницу:
   
   ```bash
   cargo run -p sandbox --bin sandbox
   ```

**Управление:**
- `WASD` + `Space`/`Shift`: Перемещение.
- `ПКМ` (зажать): Режим обзора (захват курсора).
- `T`: Переключение текстур.
- `Esc`: Выход.

### Android

   ```bash
   cargo apk run --package sandbox
   ```
