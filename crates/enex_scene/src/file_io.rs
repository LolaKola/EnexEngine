use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;

use crate::Scene;

/// Максимальный размер файла сцены — 64 MiB.
pub const MAX_SCENE_FILE_SIZE_BYTES: u64 = 64 * 1024 * 1024;

/// Стандартное расширение файлов сцен.
pub const SCENE_FILE_EXTENSION: &str = "ron";

impl Scene {
    /// Сохраняет сцену в RON-файл.
    ///
    /// Запись выполняется через временный файл в той же директории:
    /// 1. Создаём временный файл.
    /// 2. Записываем сериализованную сцену.
    /// 3. Синхронизируем данные с файловой системой.
    /// 4. Атомарно переносим временный файл на целевой путь.
    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();

        ensure!(
            !path.as_os_str().is_empty(),
            "Путь сохранения сцены не может быть пустым"
        );

        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));

        let ron = self
            .to_ron()
            .context("Не удалось сериализовать сцену перед сохранением")?;

        let mut temporary_file = NamedTempFile::new_in(parent)
            .with_context(|| {
                format!(
                    "Не удалось создать временный файл в директории {}",
                    parent.display()
                )
            })?;

        temporary_file
            .write_all(ron.as_bytes())
            .context("Не удалось записать данные сцены во временный файл")?;

        temporary_file
            .as_file()
            .sync_all()
            .context("Не удалось синхронизировать временный файл сцены")?;

        // persist заменяет целевой файл, если он уже существует.
        // Временный файл расположен в той же директории, поэтому перенос
        // не должен пересекать границы файловых систем.
        temporary_file
            .persist(path)
            .map_err(|error| error.error)
            .with_context(|| {
                format!(
                    "Не удалось сохранить файл сцены {}",
                    path.display()
                )
            })?;

        Ok(())
    }

    /// Загружает сцену из RON-файла.
    ///
    /// Существующая сцена не изменяется: from_ron создаёт новый Scene
    /// и возвращает его только после успешной проверки всех данных.
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();

        ensure!(
            !path.as_os_str().is_empty(),
            "Путь загрузки сцены не может быть пустым"
        );

        let file = File::open(path)
            .with_context(|| {
                format!("Не удалось открыть файл сцены {}", path.display())
            })?;

        let mut contents = String::new();

        // Читаем не более лимита + 1 байт, чтобы обнаружить слишком
        // большой файл и не загружать его целиком в память.
        file.take(MAX_SCENE_FILE_SIZE_BYTES + 1)
            .read_to_string(&mut contents)
            .with_context(|| {
                format!(
                    "Не удалось прочитать содержимое файла сцены {}",
                    path.display()
                )
            })?;

        ensure!(
            contents.len() as u64 <= MAX_SCENE_FILE_SIZE_BYTES,
            "Файл сцены превышает допустимый размер {} MiB",
            MAX_SCENE_FILE_SIZE_BYTES / (1024 * 1024)
        );

        Self::from_ron(&contents).with_context(|| {
            format!(
                "Не удалось восстановить сцену из файла {}",
                path.display()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scene;

    #[test]
    fn save_and_load_file_preserves_scene() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("test_scene.ron");

        let mut original = Scene::new("Test Scene");
        original.create_object("Player")?;
        original.create_object("Camera")?;

        original.save_to_file(&path)?;

        let loaded = Scene::load_from_file(&path)?;

        assert_eq!(loaded.name(), "Test Scene");
        assert_eq!(loaded.object_count(), 2);

        Ok(())
    }

    #[test]
    fn save_to_file_replaces_existing_file() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("test_scene.ron");

        let first = Scene::new("First Scene");
        first.save_to_file(&path)?;

        let second = Scene::new("Second Scene");
        second.save_to_file(&path)?;

        let loaded = Scene::load_from_file(&path)?;

        assert_eq!(loaded.name(), "Second Scene");

        Ok(())
    }

    #[test]
    fn load_from_file_rejects_invalid_ron() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("invalid_scene.ron");

        std::fs::write(&path, "this is not valid RON")?;

        let result = Scene::load_from_file(&path);

        assert!(result.is_err());

        Ok(())
    }

    #[test]
    fn load_from_file_rejects_missing_file() {
        let result = Scene::load_from_file("missing_scene.ron");

        assert!(result.is_err());
    }

    #[test]
    fn load_from_file_rejects_oversized_file() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("oversized_scene.ron");

        let file = File::create(&path)?;
        file.set_len(MAX_SCENE_FILE_SIZE_BYTES + 1)?;

        let result = Scene::load_from_file(&path);

        assert!(result.is_err());

        Ok(())
    }
}