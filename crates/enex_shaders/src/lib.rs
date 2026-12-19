//! Доступ к скомпилированным шейдерам по имени файла.
//! Таблица SHADERS генерируется в build.rs.

include!(concat!(env!("OUT_DIR"), "/shaders.rs"));

/// Отдать байты SPIR-V, например get("triangle.vert")
pub fn get(name: &str) -> Option<&'static [u8]> {
    SHADERS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, bytes)| *bytes)
}
