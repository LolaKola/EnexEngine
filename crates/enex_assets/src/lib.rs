//! Типобезопасная система CPU-ассетов Enex Engine.
//!
//! Модуль не зависит от Scene, Editor или Vulkan. Он хранит исходные данные
//! ресурсов и выдаёт generational handles, защищающие от повторного
//! использования устаревших ссылок после удаления ассета.

use std::marker::PhantomData;
use std::hash::{Hash, Hasher};

use anyhow::{ensure, Result};

// ============================================================================
// ASSET IDENTIFIERS
// ============================================================================

/// Типизированный идентификатор ресурса с защитой от устаревших ссылок.
///
/// Индекс выбирает слот хранилища, generation меняется при удалении.
/// Параметр T не занимает память и не позволяет перепутать типы ассетов.
pub struct AssetId<T> {
    index: u32,
    generation: u32,
    marker: PhantomData<fn() -> T>,
}

impl<T> AssetId<T> {
    fn new(index: u32, generation: u32) -> Self {
        Self {
            index,
            generation,
            marker: PhantomData,
        }
    }

    /// Возвращает индекс слота (для диагностики и сериализации внутренних ссылок).
    pub fn index(self) -> u32 {
        self.index
    }

    /// Возвращает поколение слота.
    pub fn generation(self) -> u32 {
        self.generation
    }
}

impl<T> Copy for AssetId<T> {}

impl<T> Clone for AssetId<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> std::fmt::Debug for AssetId<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AssetId")
            .field("index", &self.index)
            .field("generation", &self.generation)
            .finish()
    }
}

impl<T> PartialEq for AssetId<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.generation == other.generation
    }
}

impl<T> Eq for AssetId<T> {}

impl<T> Hash for AssetId<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.index.hash(state);
        self.generation.hash(state);
    }
}

/// Handle CPU-ассета. Тип T является частью идентификатора.
pub type AssetHandle<T> = AssetId<T>;

// ============================================================================
// GENERATIONAL ASSET STORE
// ============================================================================

struct AssetSlot<T> {
    generation: u32,
    value: Option<T>,
}

/// Простое типизированное хранилище ассетов.
///
/// Удалённые слоты переиспользуются с новым поколением. При переполнении
/// поколения слот навсегда выводится из оборота, чтобы не создать ABA-ссылку.
pub struct AssetStore<T> {
    slots: Vec<AssetSlot<T>>,
    free_indices: Vec<u32>,
    len: usize,
}

impl<T> AssetStore<T> {
    /// Создаёт пустое хранилище.
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_indices: Vec::new(),
            len: 0,
        }
    }

    /// Добавляет ресурс и возвращает типизированный handle.
    pub fn insert(&mut self, value: T) -> Result<AssetHandle<T>> {
        let next_len = self
            .len
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("Переполнение количества ассетов"))?;

        if let Some(index) = self.free_indices.pop() {
            let slot = self
                .slots
                .get_mut(index as usize)
                .ok_or_else(|| anyhow::anyhow!("Повреждён список свободных слотов"))?;

            if slot.value.is_some() {
                anyhow::bail!("Свободный слот ассетов уже занят");
            }

            slot.value = Some(value);
            self.len = next_len;
            return Ok(AssetId::new(index, slot.generation));
        }

        let index = u32::try_from(self.slots.len())
            .map_err(|_| anyhow::anyhow!("Исчерпаны индексы ассетов"))?;

        self.slots.push(AssetSlot {
            generation: 0,
            value: Some(value),
        });
        self.len = next_len;

        Ok(AssetId::new(index, 0))
    }

    /// Возвращает ресурс по актуальному handle.
    pub fn get(&self, handle: AssetHandle<T>) -> Option<&T> {
        let slot = self.slots.get(handle.index as usize)?;
        (slot.generation == handle.generation)
            .then_some(slot.value.as_ref())
            .flatten()
    }

    /// Возвращает изменяемый ресурс по актуальному handle.
    pub fn get_mut(&mut self, handle: AssetHandle<T>) -> Option<&mut T> {
        let slot = self.slots.get_mut(handle.index as usize)?;
        if slot.generation != handle.generation {
            return None;
        }
        slot.value.as_mut()
    }

    /// Удаляет ресурс. Устаревший или неизвестный handle возвращает None.
    pub fn remove(&mut self, handle: AssetHandle<T>) -> Option<T> {
        let slot = self.slots.get_mut(handle.index as usize)?;
        if slot.generation != handle.generation {
            return None;
        }

        let value = slot.value.take()?;
        self.len -= 1;

        // Не допускаем переполнения поколения: такой слот больше не выдаём.
        if let Some(next_generation) = slot.generation.checked_add(1) {
            slot.generation = next_generation;
            self.free_indices.push(handle.index);
        }

        Some(value)
    }

    /// Проверяет, указывает ли handle на существующий ресурс.
    pub fn contains(&self, handle: AssetHandle<T>) -> bool {
        self.get(handle).is_some()
    }

    /// Возвращает количество ресурсов в хранилище.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Проверяет, пусто ли хранилище.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Возвращает итератор по активным ресурсам и их handle.
    pub fn iter(&self) -> impl Iterator<Item = (AssetHandle<T>, &T)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let value = slot.value.as_ref()?;
                let index = u32::try_from(index).ok()?;
                Some((AssetId::new(index, slot.generation), value))
            })
    }
}

impl<T> Default for AssetStore<T> {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// MESH ASSET
// ============================================================================

/// Вершина меша в backend-независимом формате.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshVertex {
    /// Позиция вершины в локальном пространстве.
    pub position: [f32; 3],
    /// Нормаль вершины.
    pub normal: [f32; 3],
    /// Текстурные координаты.
    pub uv: [f32; 2],
}

impl MeshVertex {
    /// Создаёт вершину с явно заданными атрибутами.
    pub const fn new(position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> Self {
        Self {
            position,
            normal,
            uv,
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.position.iter().all(|value| value.is_finite()),
            "Mesh vertex position содержит NaN или Infinity"
        );
        ensure!(
            self.normal.iter().all(|value| value.is_finite()),
            "Mesh vertex normal содержит NaN или Infinity"
        );
        ensure!(
            self.uv.iter().all(|value| value.is_finite()),
            "Mesh vertex UV содержит NaN или Infinity"
        );
        Ok(())
    }
}

/// Ось-ориентированные границы меша в локальном пространстве.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshBounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl MeshBounds {
    fn from_vertices(vertices: &[MeshVertex]) -> Result<Self> {
        let first = vertices
            .first()
            .ok_or_else(|| anyhow::anyhow!("Mesh не содержит вершин"))?;

        let mut min = first.position;
        let mut max = first.position;

        for vertex in vertices.iter().skip(1) {
            for ((minimum, maximum), position) in
                min.iter_mut().zip(max.iter_mut()).zip(vertex.position)
            {
                *minimum = minimum.min(position);
                *maximum = maximum.max(position);
            }
        }

        Ok(Self { min, max })
    }

    /// Возвращает центр ограничивающего параллелепипеда.
    pub fn center(self) -> [f32; 3] {
        [
            self.min[0] * 0.5 + self.max[0] * 0.5,
            self.min[1] * 0.5 + self.max[1] * 0.5,
            self.min[2] * 0.5 + self.max[2] * 0.5,
        ]
    }

    /// Возвращает полуразмеры ограничивающего параллелепипеда.
    pub fn extents(self) -> [f32; 3] {
        [
            (self.max[0] - self.min[0]) * 0.5,
            (self.max[1] - self.min[1]) * 0.5,
            (self.max[2] - self.min[2]) * 0.5,
        ]
    }
}

/// CPU-представление геометрии меша.
///
/// Данные не зависят от Vulkan: GPU-буферы создаёт отдельный RHI-кэш.
/// Индексы хранятся как u32 для унифицированной загрузки импортированных мешей.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshAsset {
    vertices: Vec<MeshVertex>,
    indices: Vec<u32>,
    bounds: MeshBounds,
}

impl MeshAsset {
    /// Создаёт меш и проверяет геометрию до помещения в AssetStore.
    pub fn new(vertices: Vec<MeshVertex>, indices: Vec<u32>) -> Result<Self> {
        ensure!(vertices.len() >= 3, "Mesh должен содержать минимум 3 вершины");
        ensure!(!indices.is_empty(), "Mesh должен содержать индексы");
        ensure!(
            indices.len().is_multiple_of(3),
            "Количество индексов Mesh должно быть кратно 3"
        );

        for vertex in &vertices {
            vertex.validate()?;
        }

        for (index_position, index) in indices.iter().copied().enumerate() {
            ensure!(
                (index as usize) < vertices.len(),
                "Индекс Mesh {index} в позиции {index_position} выходит за границы вершин"
            );
        }

        let bounds = MeshBounds::from_vertices(&vertices)?;

        Ok(Self {
            vertices,
            indices,
            bounds,
        })
    }

    /// Возвращает вершины меша.
    pub fn vertices(&self) -> &[MeshVertex] {
        &self.vertices
    }

    /// Возвращает индексы меша.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// Возвращает локальные границы меша.
    pub fn bounds(&self) -> MeshBounds {
        self.bounds
    }

    /// Возвращает количество треугольников.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle() -> Result<MeshAsset> {
        MeshAsset::new(
            vec![
                MeshVertex::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0]),
                MeshVertex::new([2.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0]),
                MeshVertex::new([0.0, 2.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0]),
            ],
            vec![0, 1, 2],
        )
    }

    #[test]
    fn asset_store_reuses_slot_with_new_generation() -> Result<()> {
        let mut store = AssetStore::new();
        let old = store.insert(String::from("old"))?;
        assert_eq!(store.remove(old).as_deref(), Some("old"));

        let new = store.insert(String::from("new"))?;
        assert_eq!(old.index(), new.index());
        assert_ne!(old.generation(), new.generation());
        assert!(!store.contains(old));
        assert_eq!(store.get(new).map(String::as_str), Some("new"));
        Ok(())
    }

    #[test]
    fn asset_store_tracks_length_and_iteration() -> Result<()> {
        let mut store = AssetStore::new();
        let first = store.insert(10_u32)?;
        let second = store.insert(20_u32)?;
        assert_eq!(store.len(), 2);
        assert_eq!(store.iter().count(), 2);
        assert_eq!(store.remove(first), Some(10));
        assert_eq!(store.get(second), Some(&20));
        assert_eq!(store.len(), 1);
        Ok(())
    }

    #[test]
    fn asset_ids_are_type_safe() {
        let mesh_id: AssetId<MeshAsset> = AssetId::new(1, 0);
        let texture_id: AssetId<Vec<u8>> = AssetId::new(1, 0);
        assert_eq!(mesh_id.index(), texture_id.index());
        assert_eq!(mesh_id.generation(), texture_id.generation());
    }

    #[test]
    fn mesh_computes_bounds_and_triangle_count() -> Result<()> {
        let mesh = triangle()?;
        assert_eq!(mesh.triangle_count(), 1);
        assert_eq!(mesh.bounds().min, [0.0, 0.0, 0.0]);
        assert_eq!(mesh.bounds().max, [2.0, 2.0, 0.0]);
        assert_eq!(mesh.bounds().center(), [1.0, 1.0, 0.0]);
        Ok(())
    }

    #[test]
    fn mesh_rejects_out_of_range_indices() {
        let result = MeshAsset::new(
            vec![
                MeshVertex::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0]),
                MeshVertex::new([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0]),
                MeshVertex::new([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0]),
            ],
            vec![0, 1, 3],
        );
        assert!(result.is_err());
    }

    #[test]
    fn mesh_rejects_non_finite_vertex_data() {
        let result = MeshAsset::new(
            vec![
                MeshVertex::new([f32::NAN, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0]),
                MeshVertex::new([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0]),
                MeshVertex::new([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0]),
            ],
            vec![0, 1, 2],
        );
        assert!(result.is_err());
    }

    #[test]
    fn mesh_rejects_non_triangular_index_count() {
        let result = MeshAsset::new(
            vec![
                MeshVertex::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0]),
                MeshVertex::new([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0]),
                MeshVertex::new([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0]),
            ],
            vec![0, 1],
        );
        assert!(result.is_err());
    }
}
