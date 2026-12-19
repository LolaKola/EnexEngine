
 //! Enex Scene — система игровых сцен Enex Engine.
 //!
 //! Scene владеет ECS World и предоставляет высокоуровневый API
 //! для создания объектов, управления Transform и иерархией.
 //!
 //! Архитектурные принципы:
 //! - SceneObject содержит runtime Entity handle.
 //! - SceneIdentity содержит стабильный UUID объекта.
 //! - Parent хранит связь с родительским Entity.
 //! - Transform хранит локальное положение, вращение и масштаб.
 //! - World Transform вычисляется через всю цепочку родителей.
 //! - Удаление объекта удаляет всё его поддерево.

use std::collections::HashSet;

use anyhow::{ensure, Context, Result};
use enex_ecs::{Entity, World};
use glam::{Mat4, Quat, Vec3};
use uuid::Uuid;

// ============================================================================
// SERIALIZATION
// ============================================================================

// Модуль отвечает за сохранение и восстановление Scene в формате RON.
mod serialization;

pub use serialization::SCENE_FORMAT_VERSION;

// ============================================================================
// FILE I/O
// ============================================================================

// Модуль отвечает за чтение и запись файлов сцен.
mod file_io;

pub use file_io::{MAX_SCENE_FILE_SIZE_BYTES, SCENE_FILE_EXTENSION};

// ============================================================================
// SCENE OBJECT
// ============================================================================

/// Runtime handle объекта сцены.
///
/// Сам handle не является постоянным идентификатором.
/// Для сохранения и ссылок между ресурсами используется SceneIdentity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SceneObject {
    entity: Entity,
}

impl SceneObject {
    /// Возвращает внутренний runtime Entity.
    pub fn entity(self) -> Entity {
        self.entity
    }
}

// ============================================================================
// SCENE COMPONENTS
// ============================================================================

/// Постоянный идентификатор объекта сцены.
///
/// UUID не зависит от индекса и поколения runtime Entity.
/// В дальнейшем будет сериализоваться вместе со сценой.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SceneIdentity {
    pub uuid: Uuid,
}

impl SceneIdentity {
    /// Создаёт новый уникальный идентификатор.
    pub fn new() -> Self {
        Self {
            uuid: Uuid::new_v4(),
        }
    }
}

impl Default for SceneIdentity {
    fn default() -> Self {
        Self::new()
    }
}

/// Имя объекта сцены.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub value: String,
}

impl Name {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }
}

/// Локальный Transform объекта.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    /// Локальное положение относительно родителя.
    pub position: Vec3,

    /// Локальное вращение относительно родителя.
    pub rotation: Quat,

    /// Локальный масштаб относительно родителя.
    pub scale: Vec3,
}

impl Transform {
    /// Создаёт Transform со значениями по умолчанию.
    pub fn new() -> Self {
        Self::default()
    }

    /// Проверяет числовую корректность Transform перед применением.
    ///
    /// Запрещаем NaN, Infinity и нулевой Quaternion, чтобы матрицы
    /// преобразования не распространяли некорректные значения по сцене.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.position.is_finite(),
            "Transform.position содержит NaN или Infinity"
        );
        ensure!(
            self.scale.is_finite(),
            "Transform.scale содержит NaN или Infinity"
        );
        ensure!(
            self.rotation.is_finite(),
            "Transform.rotation содержит NaN или Infinity"
        );

        let rotation_length_squared = self.rotation.length_squared();

        ensure!(
            rotation_length_squared.is_finite()
                && rotation_length_squared > 1.0e-12,
            "Transform.rotation не может быть нулевым Quaternion"
        );

        Ok(())
    }

    /// Создаёт матрицу локального преобразования.
    pub fn local_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            self.scale,
            self.rotation,
            self.position,
        )
    }

    /// Устанавливает локальное положение без принятия NaN и Infinity.
    pub fn try_set_position(&mut self, position: Vec3) -> Result<()> {
        ensure!(
            position.is_finite(),
            "Position содержит NaN или Infinity"
        );

        self.position = position;
        Ok(())
    }

    /// Устанавливает нормализованное локальное вращение.
    pub fn try_set_rotation(&mut self, rotation: Quat) -> Result<()> {
        ensure!(
            rotation.is_finite(),
            "Rotation содержит NaN или Infinity"
        );

        let length_squared = rotation.length_squared();
        ensure!(
            length_squared.is_finite() && length_squared > 1.0e-12,
            "Rotation не может быть нулевым Quaternion"
        );

        self.rotation = rotation.normalize();
        Ok(())
    }

    /// Устанавливает локальный масштаб без принятия NaN и Infinity.
    pub fn try_set_scale(&mut self, scale: Vec3) -> Result<()> {
        ensure!(
            scale.is_finite(),
            "Scale содержит NaN или Infinity"
        );

        self.scale = scale;
        Ok(())
    }

    /// Устанавливает локальное положение.
    ///
    /// Для данных, поступающих извне, используйте try_set_position.
    pub fn set_position(&mut self, position: Vec3) {
        self.position = position;
    }

    /// Устанавливает локальное вращение.
    ///
    /// Для данных, поступающих извне, используйте try_set_rotation.
    pub fn set_rotation(&mut self, rotation: Quat) {
        self.rotation = rotation.normalize();
    }

    /// Устанавливает локальный масштаб.
    ///
    /// Для данных, поступающих извне, используйте try_set_scale.
    pub fn set_scale(&mut self, scale: Vec3) {
        self.scale = scale;
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

/// Связь с родительским объектом.
///
/// Компонент хранит runtime Entity родителя.
/// Сам Scene контролирует целостность иерархии.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parent(pub Entity);

// ============================================================================
// SCENE
// ============================================================================

/// Игровая сцена.
///
/// World принадлежит Scene и не предоставляется наружу для изменения.
/// Это позволяет Scene контролировать связи Parent и SceneIdentity.
pub struct Scene {
    name: String,
    world: World,
}

impl Scene {
    /// Создаёт пустую сцену.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            world: World::new(),
        }
    }

    /// Возвращает имя сцены.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Изменяет имя сцены.
    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
    }

    /// Возвращает количество объектов сцены.
    pub fn object_count(&self) -> usize {
        self.world.entity_count()
    }

    /// Проверяет, пуста ли сцена.
    pub fn is_empty(&self) -> bool {
        self.world.is_empty()
    }

    /// Проверяет существование объекта.
    pub fn contains(&self, object: SceneObject) -> bool {
        self.world.is_alive(object.entity)
    }

    /// Предоставляет неизменяемый доступ к ECS World.
    ///
    /// Изменять World напрямую запрещено:
    /// это позволило бы обходить правила Scene System.
    pub fn world(&self) -> &World {
        &self.world
    }

    // ========================================================================
    // OBJECT LIFECYCLE
    // ========================================================================

    /// Создаёт новый объект сцены.
    ///
    /// Каждый объект автоматически получает:
    /// - SceneIdentity
    /// - Name
    /// - Transform
    pub fn create_object(
        &mut self,
        name: impl Into<String>,
    ) -> Result<SceneObject> {
        let entity = self.world.spawn()?;

        // При ошибке добавления компонентов откатываем создание Entity.
        let creation_result = (|| -> Result<()> {
            self.world.insert_component(
                entity,
                SceneIdentity::new(),
            )?;

            self.world.insert_component(
                entity,
                Name::new(name),
            )?;

            self.world.insert_component(
                entity,
                Transform::default(),
            )?;

            Ok(())
        })();

        if let Err(error) = creation_result {
            self.world.despawn(entity)?;
            return Err(error).context("Не удалось создать объект сцены");
        }

        Ok(SceneObject { entity })
    }

    /// Удаляет объект и всех его потомков.
    ///
    /// Объекты удаляются снизу вверх, чтобы сначала уничтожить
    /// дочерние сущности, а затем родителя.
    pub fn destroy_object(&mut self, object: SceneObject) -> Result<bool> {
        if !self.contains(object) {
            return Ok(false);
        }

        let mut stack = vec![object.entity];
        let mut removal_order = Vec::new();
        let mut visited = HashSet::new();

        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }

            removal_order.push(current);

            // Получаем детей до изменения World.
            let children: Vec<Entity> = self
                .world
                .query::<Parent>()
                .filter_map(|(entity, parent)| {
                    (parent.0 == current).then_some(entity)
                })
                .collect();

            stack.extend(children);
        }

        // Удаляем сначала потомков, затем корневой объект.
        for entity in removal_order.into_iter().rev() {
            self.world.despawn(entity)?;
        }

        Ok(true)
    }

    // ========================================================================
    // OBJECT IDENTITY
    // ========================================================================

    /// Возвращает UUID объекта.
    pub fn object_uuid(&self, object: SceneObject) -> Option<Uuid> {
        self.world
            .get_component::<SceneIdentity>(object.entity)
            .map(|identity| identity.uuid)
    }

    /// Находит объект по постоянному UUID.
    pub fn find_by_uuid(&self, uuid: Uuid) -> Option<SceneObject> {
        self.world
            .query::<SceneIdentity>()
            .find_map(|(entity, identity)| {
                (identity.uuid == uuid).then_some(SceneObject { entity })
            })
    }

    // ========================================================================
    // NAME API
    // ========================================================================

    /// Возвращает имя объекта.
    pub fn object_name(&self, object: SceneObject) -> Option<&str> {
        self.world
            .get_component::<Name>(object.entity)
            .map(|name| name.value.as_str())
    }

    /// Изменяет имя объекта.
    pub fn rename_object(
        &mut self,
        object: SceneObject,
        name: impl Into<String>,
    ) -> Result<()> {
        ensure!(
            self.contains(object),
            "Нельзя переименовать несуществующий объект"
        );

        let name_component = self
            .world
            .get_component_mut::<Name>(object.entity)
            .context("У объекта отсутствует компонент Name")?;

        name_component.value = name.into();

        Ok(())
    }

    // ========================================================================
    // TRANSFORM API
    // ========================================================================

    /// Возвращает локальный Transform.
    pub fn local_transform(
        &self,
        object: SceneObject,
    ) -> Option<&Transform> {
        self.world.get_component::<Transform>(object.entity)
    }

    /// Изменяет Transform через безопасную транзакцию.
    ///
    /// Изменения применяются к копии. Если callback вернёт ошибку
    /// или Transform окажется некорректным, исходные данные сохраняются.
    pub fn update_transform<F>(
        &mut self,
        object: SceneObject,
        update: F,
    ) -> Result<()>
    where
        F: FnOnce(&mut Transform) -> Result<()>,
    {
        ensure!(
            self.contains(object),
            "Нельзя изменить Transform несуществующего объекта"
        );

        let mut candidate = *self
            .local_transform(object)
            .context("У объекта отсутствует компонент Transform")?;

        update(&mut candidate)
            .context("Не удалось применить изменение Transform")?;

        candidate.validate()?;
        self.set_local_transform(object, candidate)
    }

    /// Безопасно изменяет локальную позицию объекта.
    pub fn set_local_position(
        &mut self,
        object: SceneObject,
        position: Vec3,
    ) -> Result<()> {
        self.update_transform(object, |transform| {
            transform.try_set_position(position)
        })
    }

    /// Безопасно изменяет локальное вращение объекта.
    pub fn set_local_rotation(
        &mut self,
        object: SceneObject,
        rotation: Quat,
    ) -> Result<()> {
        self.update_transform(object, |transform| {
            transform.try_set_rotation(rotation)
        })
    }

    /// Безопасно изменяет локальный масштаб объекта.
    pub fn set_local_scale(
        &mut self,
        object: SceneObject,
        scale: Vec3,
    ) -> Result<()> {
        self.update_transform(object, |transform| {
            transform.try_set_scale(scale)
        })
    }

    /// Полностью заменяет локальный Transform объекта.
    pub fn set_local_transform(
        &mut self,
        object: SceneObject,
        transform: Transform,
    ) -> Result<()> {
        ensure!(
            self.contains(object),
            "Нельзя изменить Transform несуществующего объекта"
        );

        // Проверяем новые данные до получения изменяемой ссылки:
        // при ошибке старый Transform остаётся нетронутым.
        transform.validate()?;

        let current = self
            .world
            .get_component_mut::<Transform>(object.entity)
            .context("У объекта отсутствует компонент Transform")?;

        *current = transform;

        Ok(())
    }

    /// Вычисляет World Transform объекта.
    ///
    /// Матрицы родителей применяются от корня к объекту.
    /// Циклическая иерархия дополнительно проверяется на случай
    /// повреждённых данных.
    pub fn world_matrix(&self, object: SceneObject) -> Result<Mat4> {
        ensure!(
            self.contains(object),
            "Нельзя вычислить Transform несуществующего объекта"
        );

        let mut chain = Vec::new();
        let mut visited = HashSet::new();
        let mut current = Some(object.entity);

        while let Some(entity) = current {
            ensure!(
                visited.insert(entity),
                "Обнаружен цикл в иерархии Scene"
            );

            let transform = self
                .world
                .get_component::<Transform>(entity)
                .context("В иерархии объекта отсутствует Transform")?;

            chain.push(transform.local_matrix());

            current = self
                .world
                .get_component::<Parent>(entity)
                .map(|parent| parent.0);
        }

        // Собираем матрицу от корня к текущему объекту.
        let mut world_matrix = Mat4::IDENTITY;

        for local_matrix in chain.into_iter().rev() {
            world_matrix *= local_matrix;
        }

        Ok(world_matrix)
    }

    // ========================================================================
    // HIERARCHY API
    // ========================================================================

    /// Назначает объекту нового родителя.
    ///
    /// Перед изменением проверяется:
    /// - Существование дочернего объекта.
    /// - Существование родителя.
    /// - Запрет назначать объект родителем самому себе.
    /// - Отсутствие циклической зависимости.
    ///
    /// None означает, что объект становится корневым.
    pub fn set_parent(
        &mut self,
        child: SceneObject,
        parent: Option<SceneObject>,
    ) -> Result<()> {
        ensure!(
            self.contains(child),
            "Дочерний объект не существует"
        );

        if let Some(parent_object) = parent {
            ensure!(
                self.contains(parent_object),
                "Родительский объект не существует"
            );

            ensure!(
                child.entity != parent_object.entity,
                "Объект не может быть родителем самому себе"
            );

            // Проверяем всю цепочку родителей нового родителя.
            let mut current = Some(parent_object.entity);
            let mut visited = HashSet::new();

            while let Some(entity) = current {
                ensure!(
                    visited.insert(entity),
                    "В существующей иерархии обнаружен цикл"
                );

                ensure!(
                    entity != child.entity,
                    "Нельзя создать циклическую иерархию"
                );

                current = self
                    .world
                    .get_component::<Parent>(entity)
                    .map(|component| component.0);
            }
        }

        // Заменяем связь напрямую: если вставка завершится ошибкой,
        // существующий Parent не будет предварительно потерян.
        if let Some(parent_object) = parent {
            self.world.insert_component(
                child.entity,
                Parent(parent_object.entity),
            )?;
        } else {
            self.world.remove_component::<Parent>(child.entity);
        }

        Ok(())
    }

    /// Возвращает родителя объекта.
    pub fn parent(&self, child: SceneObject) -> Option<SceneObject> {
        if !self.contains(child) {
            return None;
        }

        let parent = self
            .world
            .get_component::<Parent>(child.entity)?;

        self.world
            .is_alive(parent.0)
            .then_some(SceneObject {
                entity: parent.0,
            })
    }

    /// Возвращает непосредственных детей объекта.
    pub fn children(&self, parent: SceneObject) -> Vec<SceneObject> {
        if !self.contains(parent) {
            return Vec::new();
        }

        self.world
            .query::<Parent>()
            .filter_map(|(entity, component)| {
                (component.0 == parent.entity).then_some(SceneObject {
                    entity,
                })
            })
            .collect()
    }

    /// Проверяет, является ли объект корневым.
    pub fn is_root(&self, object: SceneObject) -> bool {
        self.contains(object)
            && !self.world.has_component::<Parent>(object.entity)
    }

    /// Возвращает все корневые объекты сцены.
    pub fn root_objects(&self) -> Vec<SceneObject> {
        self.world
            .query::<Transform>()
            .filter_map(|(entity, _)| {
                (!self.world.has_component::<Parent>(entity))
                    .then_some(SceneObject { entity })
            })
            .collect()
    }
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_scene_object() -> Result<()> {
        let mut scene = Scene::new("Test Scene");

        let object = scene.create_object("Player")?;

        assert_eq!(scene.name(), "Test Scene");
        assert_eq!(scene.object_count(), 1);
        assert!(scene.contains(object));
        assert_eq!(scene.object_name(object), Some("Player"));
        assert!(scene.local_transform(object).is_some());

        Ok(())
    }

    #[test]
    fn object_has_unique_uuid() -> Result<()> {
        let mut scene = Scene::new("UUID Test");

        let first = scene.create_object("First")?;
        let second = scene.create_object("Second")?;

        let first_uuid = scene
            .object_uuid(first)
            .context("UUID первого объекта отсутствует")?;

        let second_uuid = scene
            .object_uuid(second)
            .context("UUID второго объекта отсутствует")?;

        assert_ne!(first_uuid, second_uuid);
        assert_eq!(scene.find_by_uuid(first_uuid), Some(first));
        assert_eq!(scene.find_by_uuid(second_uuid), Some(second));

        Ok(())
    }

    #[test]
    fn rename_object_works() -> Result<()> {
        let mut scene = Scene::new("Rename Test");
        let object = scene.create_object("Old Name")?;

        scene.rename_object(object, "New Name")?;

        assert_eq!(scene.object_name(object), Some("New Name"));

        Ok(())
    }

    #[test]
    fn transform_validation_rejects_non_finite_values() -> Result<()> {
        let mut transform = Transform::default();

        assert!(transform.try_set_position(Vec3::new(f32::NAN, 0.0, 0.0)).is_err());
        assert!(transform.try_set_scale(Vec3::new(1.0, f32::INFINITY, 1.0)).is_err());
        assert!(transform.try_set_rotation(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)).is_err());

        transform.try_set_position(Vec3::new(1.0, 2.0, 3.0))?;
        transform.try_set_rotation(Quat::from_rotation_y(1.0))?;
        transform.try_set_scale(Vec3::splat(2.0))?;
        transform.validate()?;

        Ok(())
    }

    #[test]
    fn set_local_transform_rejects_invalid_data_without_mutation() -> Result<()> {
        let mut scene = Scene::new("Transform Validation");
        let object = scene.create_object("Object")?;
        let original = *scene
            .local_transform(object)
            .context("Исходный Transform отсутствует")?;

        let invalid = Transform {
            position: Vec3::new(f32::NAN, 0.0, 0.0),
            ..original
        };

        assert!(scene.set_local_transform(object, invalid).is_err());
        assert_eq!(
            scene.local_transform(object),
            Some(&original)
        );

        Ok(())
    }

    #[test]
    fn failed_parent_change_preserves_existing_parent() -> Result<()> {
        let mut scene = Scene::new("Transactional Parent");
        let root = scene.create_object("Root")?;
        let child = scene.create_object("Child")?;
        let grandchild = scene.create_object("Grandchild")?;

        scene.set_parent(child, Some(root))?;
        scene.set_parent(grandchild, Some(child))?;

        assert!(scene.set_parent(root, Some(grandchild)).is_err());
        assert_eq!(scene.parent(child), Some(root));
        assert_eq!(scene.parent(grandchild), Some(child));

        Ok(())
    }

    #[test]
    fn local_transform_can_be_changed() -> Result<()> {
        let mut scene = Scene::new("Transform Test");
        let object = scene.create_object("Object")?;

        scene.update_transform(object, |transform| {
            transform.try_set_position(Vec3::new(10.0, 20.0, 30.0))?;
            transform.try_set_scale(Vec3::splat(2.0))?;
            Ok(())
        })?;

        let updated = scene
            .local_transform(object)
            .context("Transform отсутствует после изменения")?;

        assert_eq!(updated.position, Vec3::new(10.0, 20.0, 30.0));
        assert_eq!(updated.scale, Vec3::splat(2.0));

        Ok(())
    }

    #[test]
    fn update_transform_rejects_invalid_values_without_mutation() -> Result<()> {
        let mut scene = Scene::new("Transactional Transform");
        let object = scene.create_object("Object")?;
        let original = *scene
            .local_transform(object)
            .context("Исходный Transform отсутствует")?;

        let result = scene.update_transform(object, |transform| {
            transform.position.x = f32::NAN;
            Ok(())
        });

        assert!(result.is_err());
        assert_eq!(scene.local_transform(object), Some(&original));

        Ok(())
    }

    #[test]
    fn update_transform_rolls_back_when_callback_fails() -> Result<()> {
        let mut scene = Scene::new("Transform Callback Rollback");
        let object = scene.create_object("Object")?;
        let original = *scene
            .local_transform(object)
            .context("Исходный Transform отсутствует")?;

        let result = scene.update_transform(object, |transform| {
            transform.position = Vec3::new(5.0, 6.0, 7.0);
            anyhow::bail!("Имитируем ошибку редакторского изменения");
        });

        assert!(result.is_err());
        assert_eq!(scene.local_transform(object), Some(&original));

        Ok(())
    }

    #[test]
    fn parent_child_relationship_works() -> Result<()> {
        let mut scene = Scene::new("Hierarchy Test");

        let parent = scene.create_object("Parent")?;
        let child = scene.create_object("Child")?;

        scene.set_parent(child, Some(parent))?;

        assert_eq!(scene.parent(child), Some(parent));
        assert_eq!(scene.children(parent), vec![child]);
        assert!(!scene.is_root(child));
        assert!(scene.is_root(parent));

        Ok(())
    }

    #[test]
    fn removing_parent_makes_child_root() -> Result<()> {
        let mut scene = Scene::new("Hierarchy Test");

        let parent = scene.create_object("Parent")?;
        let child = scene.create_object("Child")?;

        scene.set_parent(child, Some(parent))?;
        scene.set_parent(child, None)?;

        assert_eq!(scene.parent(child), None);
        assert!(scene.is_root(child));

        Ok(())
    }

    #[test]
    fn hierarchy_rejects_self_parenting() -> Result<()> {
        let mut scene = Scene::new("Cycle Test");
        let object = scene.create_object("Object")?;

        assert!(scene.set_parent(object, Some(object)).is_err());

        Ok(())
    }

    #[test]
    fn hierarchy_rejects_cycles() -> Result<()> {
        let mut scene = Scene::new("Cycle Test");

        let first = scene.create_object("First")?;
        let second = scene.create_object("Second")?;
        let third = scene.create_object("Third")?;

        scene.set_parent(second, Some(first))?;
        scene.set_parent(third, Some(second))?;

        assert!(scene.set_parent(first, Some(third)).is_err());

        Ok(())
    }

    #[test]
    fn world_transform_includes_parent_transform() -> Result<()> {
        let mut scene = Scene::new("World Transform Test");

        let parent = scene.create_object("Parent")?;
        let child = scene.create_object("Child")?;

        // Настраиваем Transform через транзакционный API Scene.
        scene.update_transform(parent, |transform| {
            transform.try_set_position(Vec3::new(10.0, 0.0, 0.0))
        })?;

        scene.update_transform(child, |transform| {
            transform.try_set_position(Vec3::new(0.0, 5.0, 0.0))
        })?;

        scene.set_parent(child, Some(parent))?;

        let matrix = scene.world_matrix(child)?;
        let position = matrix.transform_point3(Vec3::ZERO);

        assert!((position.x - 10.0).abs() < 0.001);
        assert!((position.y - 5.0).abs() < 0.001);
        assert!(position.z.abs() < 0.001);

        Ok(())
    }

    #[test]
    fn destroy_object_removes_its_subtree() -> Result<()> {
        let mut scene = Scene::new("Destroy Test");

        let parent = scene.create_object("Parent")?;
        let child = scene.create_object("Child")?;
        let grandchild = scene.create_object("Grandchild")?;
        let unrelated = scene.create_object("Unrelated")?;

        scene.set_parent(child, Some(parent))?;
        scene.set_parent(grandchild, Some(child))?;

        assert!(scene.destroy_object(parent)?);

        assert!(!scene.contains(parent));
        assert!(!scene.contains(child));
        assert!(!scene.contains(grandchild));
        assert!(scene.contains(unrelated));
        assert_eq!(scene.object_count(), 1);

        Ok(())
    }

    #[test]
    fn root_objects_returns_only_objects_without_parent() -> Result<()> {
        let mut scene = Scene::new("Roots Test");

        let first = scene.create_object("First")?;
        let second = scene.create_object("Second")?;
        let child = scene.create_object("Child")?;

        scene.set_parent(child, Some(first))?;

        let roots = scene.root_objects();

        assert_eq!(roots.len(), 2);
        assert!(roots.contains(&first));
        assert!(roots.contains(&second));
        assert!(!roots.contains(&child));

        Ok(())
    }

    #[test]
    fn destroying_invalid_object_returns_false() -> Result<()> {
        let mut scene = Scene::new("Destroy Test");
        let object = scene.create_object("Object")?;

        assert!(scene.destroy_object(object)?);
        assert!(!scene.destroy_object(object)?);

        Ok(())
    }
}
