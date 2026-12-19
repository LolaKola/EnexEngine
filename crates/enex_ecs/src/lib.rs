
 //! Enex ECS — базовая Entity Component System движка.
 //!
 //! Архитектурные принципы:
 //! - Entity идентифицируется индексом и поколением.
 //! - Компоненты хранятся отдельно друг от друга.
 //! - ECS не зависит от Renderer, Vulkan, Platform и Editor.
 //! - Удаление Entity очищает её компоненты во всех хранилищах.
 //! - Runtime Entity ID не является постоянным UUID объекта сцены.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;

use anyhow::{anyhow, ensure, Context, Result};

// ============================================================================
// ENTITY
// ============================================================================

/// Runtime-идентификатор сущности.
///
/// Индекс определяет слот внутри World.
/// Поколение защищает от использования устаревших Entity после удаления.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    /// Возвращает индекс Entity.
    pub fn index(self) -> u32 {
        self.index
    }

    /// Возвращает поколение Entity.
    pub fn generation(self) -> u32 {
        self.generation
    }
}

impl fmt::Display for Entity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.index, self.generation)
    }
}

/// Состояние одного слота Entity.
#[derive(Debug)]
struct EntitySlot {
    generation: u32,
    alive: bool,
}

// ============================================================================
// COMPONENT
// ============================================================================

/// Компонент ECS.
///
/// Любой тип, реализующий Any + Send + Sync, автоматически становится
/// компонентом. Компоненты должны содержать данные, а не управлять World.
pub trait Component: Any + Send + Sync {}

impl<T> Component for T where T: Any + Send + Sync {}

// ============================================================================
// COMPONENT STORAGE
// ============================================================================

/// Стирание конкретного типа хранилища компонентов.
///
/// Нужно, чтобы World мог хранить хранилища разных типов в одном HashMap.
trait ErasedStorage: Any + Send + Sync {
    fn as_any(&self) -> &dyn Any;

    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// Удаляет компонент конкретной Entity.
    fn remove_entity(&mut self, entity: Entity);
}

/// Типизированное хранилище компонентов.
struct Storage<T: Component> {
    values: HashMap<Entity, T>,
}

impl<T: Component> Default for Storage<T> {
    fn default() -> Self {
        Self {
            values: HashMap::new(),
        }
    }
}

impl<T: Component> Storage<T> {
    /// Возвращает итератор по Entity и её компонентам.
    fn iter(&self) -> impl Iterator<Item = (Entity, &T)> + '_ {
        self.values
            .iter()
            .map(|(entity, component)| (*entity, component))
    }
}

impl<T: Component> ErasedStorage for Storage<T> {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn remove_entity(&mut self, entity: Entity) {
        self.values.remove(&entity);
    }
}

// ============================================================================
// WORLD
// ============================================================================

/// World — владелец Entity и всех хранилищ компонентов.
///
/// Один World соответствует одному независимому ECS-контексту.
/// В дальнейшем Scene будет владеть собственным World.
pub struct World {
    /// Слоты Entity.
    entities: Vec<EntitySlot>,

    /// Индексы свободных слотов.
    free_indices: Vec<u32>,

    /// Хранилища компонентов по TypeId.
    storages: HashMap<TypeId, Box<dyn ErasedStorage>>,

    /// Количество существующих Entity.
    alive_count: usize,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    /// Создаёт пустой World.
    pub fn new() -> Self {
        Self {
            entities: Vec::new(),
            free_indices: Vec::new(),
            storages: HashMap::new(),
            alive_count: 0,
        }
    }

    // ========================================================================
    // ENTITY LIFECYCLE
    // ========================================================================

    /// Создаёт новую Entity.
    ///
    /// Если есть свободный слот, он используется повторно с новым поколением.
    /// При переполнении диапазона индексов возвращается ошибка.
    pub fn spawn(&mut self) -> Result<Entity> {
        if let Some(index) = self.free_indices.pop() {
            let slot = self
                .entities
                .get_mut(index as usize)
                .context("Свободный слот Entity отсутствует")?;

            ensure!(
                !slot.alive,
                "Попытка повторно использовать активный слот Entity"
            );

            slot.alive = true;
            self.alive_count += 1;

            return Ok(Entity {
                index,
                generation: slot.generation,
            });
        }

        let index = u32::try_from(self.entities.len())
            .context("Превышено максимальное количество Entity")?;

        self.entities.push(EntitySlot {
            generation: 0,
            alive: true,
        });

        self.alive_count += 1;

        Ok(Entity {
            index,
            generation: 0,
        })
    }

    /// Удаляет Entity и все её компоненты.
    ///
    /// Возвращает false, если Entity уже удалена или её поколение устарело.
    pub fn despawn(&mut self, entity: Entity) -> Result<bool> {
        if !self.is_alive(entity) {
            return Ok(false);
        }

        // Сначала очищаем компоненты во всех хранилищах.
        for storage in self.storages.values_mut() {
            storage.remove_entity(entity);
        }

        // После очистки компонентов освобождаем слот.
        let slot = self
            .entities
            .get_mut(entity.index as usize)
            .context("Слот Entity неожиданно отсутствует")?;

        slot.alive = false;
        self.alive_count -= 1;

        // Не допускаем переполнения поколения:
        // слот с максимальным поколением больше не переиспользуется.
        if let Some(next_generation) = slot.generation.checked_add(1) {
            slot.generation = next_generation;
            self.free_indices.push(entity.index);
        }

        Ok(true)
    }

    /// Проверяет, существует ли Entity с указанным поколением.
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities
            .get(entity.index as usize)
            .is_some_and(|slot| {
                slot.alive && slot.generation == entity.generation
            })
    }

    /// Возвращает количество активных Entity.
    pub fn entity_count(&self) -> usize {
        self.alive_count
    }

    /// Проверяет, пустой ли World.
    pub fn is_empty(&self) -> bool {
        self.alive_count == 0
    }

    // ========================================================================
    // COMPONENT STORAGE ACCESS
    // ========================================================================

    /// Получает хранилище конкретного типа компонентов.
    fn storage<T: Component>(&self) -> Option<&Storage<T>> {
        self.storages
            .get(&TypeId::of::<T>())?
            .as_any()
            .downcast_ref::<Storage<T>>()
    }

    /// Получает изменяемое хранилище конкретного типа компонентов.
    fn storage_mut<T: Component>(&mut self) -> Result<&mut Storage<T>> {
        let storage = self
            .storages
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(Storage::<T>::default()));

        storage
            .as_any_mut()
            .downcast_mut::<Storage<T>>()
            .ok_or_else(|| anyhow!("Несовпадение типа хранилища компонентов"))
    }

    // ========================================================================
    // COMPONENT API
    // ========================================================================

    /// Добавляет компонент к Entity.
    ///
    /// Если компонент этого типа уже существует, он заменяется,
    /// а старое значение возвращается вызывающему коду.
    pub fn insert_component<T: Component>(
        &mut self,
        entity: Entity,
        component: T,
    ) -> Result<Option<T>> {
        ensure!(
            self.is_alive(entity),
            "Нельзя добавить компонент к несуществующей Entity: {entity}"
        );

        let storage = self.storage_mut::<T>()?;

        Ok(storage.values.insert(entity, component))
    }

    /// Получает неизменяемую ссылку на компонент.
    pub fn get_component<T: Component>(&self, entity: Entity) -> Option<&T> {
        if !self.is_alive(entity) {
            return None;
        }

        self.storage::<T>()?.values.get(&entity)
    }

    /// Получает изменяемую ссылку на компонент.
    pub fn get_component_mut<T: Component>(
        &mut self,
        entity: Entity,
    ) -> Option<&mut T> {
        if !self.is_alive(entity) {
            return None;
        }

        self.storage_mut::<T>().ok()?.values.get_mut(&entity)
    }

    /// Удаляет компонент определённого типа.
    pub fn remove_component<T: Component>(
        &mut self,
        entity: Entity,
    ) -> Option<T> {
        if !self.is_alive(entity) {
            return None;
        }

        self.storage_mut::<T>().ok()?.values.remove(&entity)
    }

    /// Проверяет наличие компонента у Entity.
    pub fn has_component<T: Component>(&self, entity: Entity) -> bool {
        self.get_component::<T>(entity).is_some()
    }

    /// Возвращает количество компонентов конкретного типа.
    pub fn component_count<T: Component>(&self) -> usize {
        self.storage::<T>()
            .map_or(0, |storage| storage.values.len())
    }

    // ========================================================================
    // QUERY API
    // ========================================================================

    /// Возвращает все Entity, у которых есть компонент T.
    ///
    /// Результат является итератором по Entity и ссылке на компонент.
    pub fn query<T: Component>(
        &self,
    ) -> Box<dyn Iterator<Item = (Entity, &T)> + '_> {
        match self.storage::<T>() {
            Some(storage) => Box::new(storage.iter()),
            None => Box::new(std::iter::empty()),
        }
    }

    /// Возвращает Entity, у которых одновременно есть компоненты A и B.
    ///
    /// Ссылки остаются неизменяемыми на время жизни результата.
    pub fn query2<A: Component, B: Component>(
        &self,
    ) -> Vec<(Entity, &A, &B)> {
        let Some(storage_a) = self.storage::<A>() else {
            return Vec::new();
        };

        storage_a
            .iter()
            .filter_map(|(entity, component_a)| {
                let component_b = self.get_component::<B>(entity)?;

                Some((entity, component_a, component_b))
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

    #[derive(Debug, PartialEq)]
    struct Position {
        x: f32,
        y: f32,
    }

    #[derive(Debug, PartialEq)]
    struct Health {
        value: u32,
    }

    #[test]
    fn spawn_creates_alive_entity() -> Result<()> {
        let mut world = World::new();

        let entity = world.spawn()?;

        assert!(world.is_alive(entity));
        assert_eq!(world.entity_count(), 1);
        assert!(!world.is_empty());

        Ok(())
    }

    #[test]
    fn insert_and_get_component() -> Result<()> {
        let mut world = World::new();
        let entity = world.spawn()?;

        world.insert_component(
            entity,
            Position { x: 10.0, y: 20.0 },
        )?;

        let position = world
            .get_component::<Position>(entity)
            .context("Компонент Position не найден")?;

        assert_eq!(position.x, 10.0);
        assert_eq!(position.y, 20.0);

        Ok(())
    }

    #[test]
    fn mutable_component_access_works() -> Result<()> {
        let mut world = World::new();
        let entity = world.spawn()?;

        world.insert_component(
            entity,
            Position { x: 1.0, y: 2.0 },
        )?;

        let position = world
            .get_component_mut::<Position>(entity)
            .context("Компонент Position не найден")?;

        position.x = 50.0;

        assert_eq!(
            world.get_component::<Position>(entity),
            Some(&Position { x: 50.0, y: 2.0 })
        );

        Ok(())
    }

    #[test]
    fn remove_component_works() -> Result<()> {
        let mut world = World::new();
        let entity = world.spawn()?;

        world.insert_component(
            entity,
            Health { value: 100 },
        )?;

        let removed = world.remove_component::<Health>(entity);

        assert_eq!(removed, Some(Health { value: 100 }));
        assert!(!world.has_component::<Health>(entity));

        Ok(())
    }

    #[test]
    fn despawn_removes_all_components() -> Result<()> {
        let mut world = World::new();
        let entity = world.spawn()?;

        world.insert_component(
            entity,
            Position { x: 1.0, y: 2.0 },
        )?;

        world.insert_component(
            entity,
            Health { value: 100 },
        )?;

        assert!(world.despawn(entity)?);

        assert!(!world.is_alive(entity));
        assert_eq!(world.entity_count(), 0);
        assert_eq!(world.component_count::<Position>(), 0);
        assert_eq!(world.component_count::<Health>(), 0);

        Ok(())
    }

    #[test]
    fn reused_entity_slot_has_new_generation() -> Result<()> {
        let mut world = World::new();

        let first = world.spawn()?;

        assert!(world.despawn(first)?);

        let second = world.spawn()?;

        assert_eq!(first.index(), second.index());
        assert_ne!(first.generation(), second.generation());

        assert!(!world.is_alive(first));
        assert!(world.is_alive(second));

        Ok(())
    }

    #[test]
    fn stale_entity_cannot_access_components() -> Result<()> {
        let mut world = World::new();

        let first = world.spawn()?;

        world.insert_component(
            first,
            Position { x: 1.0, y: 2.0 },
        )?;

        world.despawn(first)?;

        let second = world.spawn()?;

        assert_eq!(first.index(), second.index());
        assert_ne!(first.generation(), second.generation());

        assert!(world.get_component::<Position>(first).is_none());
        assert!(world.get_component::<Position>(second).is_none());

        Ok(())
    }

    #[test]
    fn query_returns_matching_entities() -> Result<()> {
        let mut world = World::new();

        let first = world.spawn()?;
        let second = world.spawn()?;
        let third = world.spawn()?;

        world.insert_component(
            first,
            Position { x: 1.0, y: 1.0 },
        )?;

        world.insert_component(
            second,
            Position { x: 2.0, y: 2.0 },
        )?;

        world.insert_component(
            third,
            Health { value: 100 },
        )?;

        let entities: Vec<Entity> = world
            .query::<Position>()
            .map(|(entity, _)| entity)
            .collect();

        assert_eq!(entities.len(), 2);
        assert!(entities.contains(&first));
        assert!(entities.contains(&second));
        assert!(!entities.contains(&third));

        Ok(())
    }

    #[test]
    fn query2_returns_intersection() -> Result<()> {
        let mut world = World::new();

        let first = world.spawn()?;
        let second = world.spawn()?;

        world.insert_component(
            first,
            Position { x: 5.0, y: 10.0 },
        )?;

        world.insert_component(
            first,
            Health { value: 100 },
        )?;

        world.insert_component(
            second,
            Position { x: 20.0, y: 30.0 },
        )?;

        let results = world.query2::<Position, Health>();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, first);
        assert_eq!(results[0].1.x, 5.0);
        assert_eq!(results[0].2.value, 100);

        Ok(())
    }

    #[test]
    fn duplicate_component_insert_replaces_old_value() -> Result<()> {
        let mut world = World::new();
        let entity = world.spawn()?;

        world.insert_component(
            entity,
            Health { value: 100 },
        )?;

        let previous = world.insert_component(
            entity,
            Health { value: 50 },
        )?;

        assert_eq!(previous, Some(Health { value: 100 }));
        assert_eq!(
            world.get_component::<Health>(entity),
            Some(&Health { value: 50 })
        );

        Ok(())
    }
}
