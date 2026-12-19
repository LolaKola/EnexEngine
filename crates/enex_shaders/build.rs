//! Компиляция GLSL → SPIR-V на этапе сборки.
//! Ищем glslc в Vulkan SDK, компилируем все шейдеры из /shaders,
//! генерируем таблицу "имя → байты", которую подключаем в lib.rs.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let shader_dir = manifest.join("../../shaders");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    // Пересобираем, если поменялся любой шейдер
    println!("cargo:rerun-if-changed={}", shader_dir.display());
    println!("cargo:rerun-if-env-changed=VULKAN_SDK");

    let glslc = find_glslc();

    // Собираем список файлов и сортируем — чтобы сборка была детерминированной
    let mut files: Vec<PathBuf> = fs::read_dir(&shader_dir)
        .expect("Папка /shaders не найдена")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("vert") | Some("frag") | Some("comp")
            )
        })
        .collect();
    files.sort();

    let mut table = String::from("pub static SHADERS: &[(&str, &[u8])] = &[\n");

    for path in files {
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        println!("cargo:rerun-if-changed={}", path.display());

        let out = out_dir.join(format!("{name}.spv"));
        // --target-env=vulkan1.2: не используем инструкции новее, чем нужно для Android
        let status = Command::new(&glslc)
            .arg("--target-env=vulkan1.2")
            .arg("-o")
            .arg(&out)
            .arg(&path)
            .status()
            .expect("Не удалось запустить glslc — проверь установку Vulkan SDK");

        assert!(status.success(), "Ошибка компиляции шейдера: {name}");

        // Дописываем строку в генерируемую таблицу
        table.push_str("    (\"");
        table.push_str(&name);
        table.push_str("\", include_bytes!(concat!(env!(\"OUT_DIR\"), \"/");
        table.push_str(&name);
        table.push_str(".spv\")) as &[u8]),\n");
    }
    table.push_str("];\n");

    fs::write(out_dir.join("shaders.rs"), table).unwrap();
}

/// Ищем glslc: сначала в Vulkan SDK, потом в PATH
fn find_glslc() -> PathBuf {
    if let Ok(sdk) = env::var("VULKAN_SDK") {
        let win = PathBuf::from(&sdk).join("Bin").join("glslc.exe");
        if win.exists() {
            return win;
        }
        let nix = PathBuf::from(&sdk).join("bin").join("glslc");
        if nix.exists() {
            return nix;
        }
    }
    PathBuf::from("glslc")
}
