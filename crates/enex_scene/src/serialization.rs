//! Сериализация игровых сцен Enex Engine.
//!
//! В файл записываются постоянные UUID, а не runtime Entity.
//! Это позволяет восстановить сцену с новыми ECS-идентификаторами.
//!
//! Загрузка выполняется в новый Scene. Исходная сцена не изменяется,
//! а частично загруженный объект не возвращается вызывающему коду.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, ensure, Result};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    Name,
    Parent,
    Scene,
    SceneIdentity,
    SceneObject,
    Transform,
};

/// Текущая версия формата файла сцены.
///
/// При несовместимых изменениях структуры необходимо увеличивать версию
/// и добавлять миграцию старых форматов.
pub const SCENE_FORMAT_VERSION: u32 = 1;

/// Корневой DTO документа сцены.
///
/// Это структура файла, а не внутреннее представление Scene.
#[derive(Debug, Serialize, Deserialize)]
struct SceneDocument {
    version: u32,
    name: String,
    objects: Vec<SerializedObject>,
}

/// DTO одного объекта сцены.
///
/// Все связи между объектами хранятся через UUID.
/// Runtime Entity в файл не попадает.
#[derive(Debug, Serialize, Deserialize)]
struct SerializedObject {
    uuid: String,
    name: String,
    position: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
    parent: Option<String>,
}

/// Проверяет, что все значения массива являются конечными числами.
fn ensure_finite<const N: usize>(
    values: &[f32; N],
    field_name: &str,
) -> Result<()> {
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "Поле {field_name} содержит NaN или Infinity"
    );

    Ok(())
}

/// Преобразует DTO Transform во внутренний Transform.
///
/// Quaternion проверяется на конечность и ненулевую длину,
/// после чего нормализуется.
fn deserialize_transform(
    object: &SerializedObject,
) -> Result<Transform> {
    ensure_finite(&object.position, "position")?;
    ensure_finite(&object.rotation, "rotation")?;
    ensure_finite(&object.scale, "scale")?;

    let rotation = Quat::from_xyzw(
        object.rotation[0],
        object.rotation[1],
        object.rotation[2],
        object.rotation[3],
    );

    let rotation_length_squared = rotation.length_squared();

    ensure!(
        rotation_length_squared.is_finite()
            && rotation_length_squared > 1.0e-12,
        "Объект {} содержит некорректный Quaternion",
        object.uuid
    );

    Ok(Transform {
        position: Vec3::from_array(object.position),
        rotation: rotation.normalize(),
        scale: Vec3::from_array(object.scale),
    })
}

/// Разбирает UUID из DTO.
fn parse_object_uuid(object: &SerializedObject) -> Result<Uuid> {
    Uuid::parse_str(&object.uuid)
        .with_context(|| {
            format!(
                "Некорректный UUID объекта сцены: {}",
                object.uuid
            )
        })
}

/// Проверяет ссылки на родителей и отсутствие циклов.
///
/// Все UUID объектов должны быть уникальными.
/// Каждый указанный родитель должен присутствовать в документе.
fn validate_hierarchy(
    objects: &[SerializedObject],
    uuid_by_text: &HashMap<String, Uuid>,
) -> Result<HashMap<Uuid, Option<Uuid>>> {
    let mut parent_by_uuid = HashMap::with_capacity(objects.len());

    for object in objects {
        let child_uuid = *uuid_by_text
            .get(&object.uuid)
            .context("UUID объекта отсутствует в таблице проверки")?;

        let parent_uuid = match object.parent.as_deref() {
            Some(parent_text) => {
                let parent_uuid = Uuid::parse_str(parent_text)
                    .with_context(|| {
                        format!(
                            "Некорректный UUID родителя объекта {}",
                            object.uuid
                        )
                    })?;

                ensure!(
                    parent_uuid != child_uuid,
                    "Объект {} не может быть родителем самому себе",
                    object.uuid
                );

                ensure!(
                    uuid_by_text
                        .values()
                        .any(|candidate| *candidate == parent_uuid),
                    "У объекта {} отсутствует родитель {}",
                    object.uuid,
                    parent_text
                );

                Some(parent_uuid)
            }
            None => None,
        };

        parent_by_uuid.insert(child_uuid, parent_uuid);
    }

    // Проверяем каждую цепочку родителей на циклические зависимости.
    for start_uuid in parent_by_uuid.keys().copied() {
        let mut current = Some(start_uuid);
        let mut visited = HashSet::new();

        while let Some(uuid) = current {
            ensure!(
                visited.insert(uuid),
                "В документе сцены обнаружен цикл иерархии"
            );

            current = parent_by_uuid
                .get(&uuid)
                .copied()
                .flatten();
        }
    }

    Ok(parent_by_uuid)
}

impl Scene {
    /// Сериализует сцену в RON.
    ///
    /// Перед сохранением проверяется целостность обязательных компонентов.
    /// Объекты сортируются по UUID для более стабильного diff файлов.
    pub fn to_ron(&self) -> Result<String> {
        let mut objects = Vec::with_capacity(self.object_count());

        for (entity, identity) in self.world.query::<SceneIdentity>() {
            let name = self
                .world
                .get_component::<Name>(entity)
                .with_context(|| {
                    format!(
                        "У объекта {} отсутствует компонент Name",
                        identity.uuid
                    )
                })?;

            let transform = self
                .world
                .get_component::<Transform>(entity)
                .with_context(|| {
                    format!(
                        "У объекта {} отсутствует компонент Transform",
                        identity.uuid
                    )
                })?;

            let parent_uuid = match self
                .world
                .get_component::<Parent>(entity)
            {
                Some(parent) => {
                    let parent_identity = self
                        .world
                        .get_component::<SceneIdentity>(parent.0)
                        .with_context(|| {
                            format!(
                                "У родителя объекта {} отсутствует SceneIdentity",
                                identity.uuid
                            )
                        })?;

                    Some(parent_identity.uuid.to_string())
                }
                None => None,
            };

            let serialized = SerializedObject {
                uuid: identity.uuid.to_string(),
                name: name.value.clone(),
                position: transform.position.to_array(),
                rotation: [
                    transform.rotation.x,
                    transform.rotation.y,
                    transform.rotation.z,
                    transform.rotation.w,
                ],
                scale: transform.scale.to_array(),
                parent: parent_uuid,
            };

            // Не сохраняем некорректные числовые значения.
            ensure_finite(
                &serialized.position,
                "position",
            )?;

            ensure_finite(
                &serialized.rotation,
                "rotation",
            )?;

            ensure_finite(
                &serialized.scale,
                "scale",
            )?;

            let rotation_length_squared =
                transform.rotation.length_squared();

            ensure!(
                rotation_length_squared.is_finite()
                    && rotation_length_squared > 1.0e-12,
                "Объект {} содержит некорректный Quaternion",
                identity.uuid
            );

            objects.push(serialized);
        }

        // Сортировка делает результат менее зависимым от порядка HashMap.
        objects.sort_by(|left, right| left.uuid.cmp(&right.uuid));

        let document = SceneDocument {
            version: SCENE_FORMAT_VERSION,
            name: self.name().to_owned(),
            objects,
        };

        ron::ser::to_string_pretty(
            &document,
            ron::ser::PrettyConfig::default(),
        )
        .context("Не удалось сериализовать Scene в RON")
    }

    /// Загружает Scene из RON.
    ///
    /// Создаётся новый World. Сначала восстанавливаются все объекты,
    /// затем связи Parent. Это гарантирует, что родитель может находиться
    /// в документе после своего ребёнка.
    ///
    /// При любой ошибке частично созданная сцена отбрасывается.
    pub fn from_ron(source: &str) -> Result<Self> {
        let document: SceneDocument = ron::from_str(source)
            .context("Не удалось разобрать RON-документ сцены")?;

        ensure!(
            document.version == SCENE_FORMAT_VERSION,
            "Неподдерживаемая версия сцены: {}. Поддерживается версия {}",
            document.version,
            SCENE_FORMAT_VERSION
        );

        // Первый проход: проверяем UUID, Transform и дубликаты.
        let mut uuid_by_text = HashMap::with_capacity(
            document.objects.len(),
        );

        // Проверяем уникальность именно UUID, а не строкового представления.
        let mut seen_uuids = HashSet::with_capacity(
            document.objects.len(),
        );

        let mut parsed_uuids = Vec::with_capacity(
            document.objects.len(),
        );

        for object in &document.objects {
            let uuid = parse_object_uuid(object)?;

            ensure!(
                seen_uuids.insert(uuid),
                "В документе обнаружен повторяющийся UUID: {}",
                object.uuid
            );

            uuid_by_text.insert(object.uuid.clone(), uuid);
            parsed_uuids.push(uuid);

            // Проверяем Transform до создания ECS-объектов.
            deserialize_transform(object)?;
        }

        // Второй проход: проверяем всю иерархию до создания Scene.
        let parent_by_uuid = validate_hierarchy(
            &document.objects,
            &uuid_by_text,
        )?;

        // Новый Scene является временным результатом загрузки.
        // Если ниже возникнет ошибка, он будет уничтожен автоматически.
        let mut scene = Scene::new(document.name);

        let mut object_by_uuid = HashMap::with_capacity(
            document.objects.len(),
        );

        // Третий проход: создаём все объекты без родителей.
        for (object, uuid) in document
            .objects
            .iter()
            .zip(parsed_uuids.iter().copied())
        {
            let scene_object = scene.create_object(
                object.name.clone(),
            )?;

            // Заменяем временный UUID на сохранённый.
            scene.world.insert_component(
                scene_object.entity,
                SceneIdentity { uuid },
            )?;

            // Восстанавливаем Transform.
            let transform = deserialize_transform(object)?;

            scene.set_local_transform(
                scene_object,
                transform,
            )?;

            object_by_uuid.insert(uuid, scene_object);
        }

        // Четвёртый проход: восстанавливаем связи Parent.
        for uuid in parsed_uuids.iter().copied() {
            let Some(parent_uuid) = parent_by_uuid
                .get(&uuid)
                .copied()
                .flatten()
            else {
                continue;
            };

            let child = *object_by_uuid
                .get(&uuid)
                .context("Не удалось найти загруженный дочерний объект")?;

            let parent = *object_by_uuid
                .get(&parent_uuid)
                .context("Не удалось найти загруженного родителя")?;

            scene.set_parent(child, Some(parent))?;
        }

        Ok(scene)
    }
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    use anyhow::{Context, Result};
    use glam::Vec3;

    #[test]
    fn scene_roundtrip_preserves_objects_and_hierarchy() -> Result<()> {
        let mut original = Scene::new("Serialization Test");

        let parent = original.create_object("Parent")?;
        let child = original.create_object("Child")?;

        original
            .local_transform_mut(parent)
            .context("Transform родителя отсутствует")?
            .position = Vec3::new(10.0, 20.0, 30.0);

        original
            .local_transform_mut(child)
            .context("Transform ребёнка отсутствует")?
            .position = Vec3::new(1.0, 2.0, 3.0);

        original.set_parent(child, Some(parent))?;

        let parent_uuid = original
            .object_uuid(parent)
            .context("UUID родителя отсутствует")?;

        let child_uuid = original
            .object_uuid(child)
            .context("UUID ребёнка отсутствует")?;

        let serialized = original.to_ron()?;
        let restored = Scene::from_ron(&serialized)?;

        assert_eq!(restored.name(), "Serialization Test");
        assert_eq!(restored.object_count(), 2);

        let restored_parent = restored
            .find_by_uuid(parent_uuid)
            .context("Родитель не восстановлен")?;

        let restored_child = restored
            .find_by_uuid(child_uuid)
            .context("Ребёнок не восстановлен")?;

        assert_eq!(
            restored.object_name(restored_parent),
            Some("Parent")
        );

        assert_eq!(
            restored.object_name(restored_child),
            Some("Child")
        );

        assert_eq!(
            restored.parent(restored_child),
            Some(restored_parent)
        );

        let restored_position = restored
            .local_transform(restored_child)
            .context("Transform ребёнка не восстановлен")?
            .position;

        assert_eq!(
            restored_position,
            Vec3::new(1.0, 2.0, 3.0)
        );

        Ok(())
    }

    #[test]
    fn empty_scene_roundtrip_works() -> Result<()> {
        let original = Scene::new("Empty Scene");

        let serialized = original.to_ron()?;
        let restored = Scene::from_ron(&serialized)?;

        assert_eq!(restored.name(), "Empty Scene");
        assert!(restored.is_empty());

        Ok(())
    }

    #[test]
    fn invalid_ron_returns_error() {
        let result = Scene::from_ron("this is not valid RON");

        assert!(result.is_err());
    }

    #[test]
    fn duplicate_uuid_is_rejected() -> Result<()> {
        let uuid = Uuid::new_v4();

        let document = SceneDocument {
            version: SCENE_FORMAT_VERSION,
            name: "Duplicate UUID".to_owned(),
            objects: vec![
                SerializedObject {
                    uuid: uuid.to_string(),
                    name: "First".to_owned(),
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                    parent: None,
                },
                SerializedObject {
                    uuid: uuid.to_string(),
                    name: "Second".to_owned(),
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                    parent: None,
                },
            ],
        };

        let source = ron::to_string(&document)?;
        assert!(Scene::from_ron(&source).is_err());

        Ok(())
    }

    #[test]
    fn missing_parent_is_rejected() -> Result<()> {
        let object_uuid = Uuid::new_v4();
        let missing_parent_uuid = Uuid::new_v4();

        let document = SceneDocument {
            version: SCENE_FORMAT_VERSION,
            name: "Missing Parent".to_owned(),
            objects: vec![
                SerializedObject {
                    uuid: object_uuid.to_string(),
                    name: "Child".to_owned(),
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                    parent: Some(missing_parent_uuid.to_string()),
                },
            ],
        };

        let source = ron::to_string(&document)?;
        assert!(Scene::from_ron(&source).is_err());

        Ok(())
    }

    #[test]
    fn cyclic_hierarchy_is_rejected() -> Result<()> {
        let first_uuid = Uuid::new_v4();
        let second_uuid = Uuid::new_v4();

        let document = SceneDocument {
            version: SCENE_FORMAT_VERSION,
            name: "Cyclic Hierarchy".to_owned(),
            objects: vec![
                SerializedObject {
                    uuid: first_uuid.to_string(),
                    name: "First".to_owned(),
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                    parent: Some(second_uuid.to_string()),
                },
                SerializedObject {
                    uuid: second_uuid.to_string(),
                    name: "Second".to_owned(),
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                    parent: Some(first_uuid.to_string()),
                },
            ],
        };

        let source = ron::to_string(&document)?;
        assert!(Scene::from_ron(&source).is_err());

        Ok(())
    }

    #[test]
    fn invalid_quaternion_is_rejected() -> Result<()> {
        let uuid = Uuid::new_v4();

        let document = SceneDocument {
            version: SCENE_FORMAT_VERSION,
            name: "Invalid Quaternion".to_owned(),
            objects: vec![
                SerializedObject {
                    uuid: uuid.to_string(),
                    name: "Object".to_owned(),
                    position: [0.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0, 0.0],
                    scale: [1.0, 1.0, 1.0],
                    parent: None,
                },
            ],
        };

        let source = ron::to_string(&document)?;
        assert!(Scene::from_ron(&source).is_err());

        Ok(())
    }

    #[test]
    fn unsupported_version_is_rejected() -> Result<()> {
        let document = SceneDocument {
            version: SCENE_FORMAT_VERSION + 1,
            name: "Future Scene".to_owned(),
            objects: Vec::new(),
        };

        let source = ron::to_string(&document)?;
        assert!(Scene::from_ron(&source).is_err());

        Ok(())
    }
}