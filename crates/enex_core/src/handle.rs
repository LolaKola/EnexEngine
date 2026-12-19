//! Handle<T> — безопасная ссылка на ресурс (текстура, меш, материал).
//! Внутри: индекс + поколение (generation).
//! Поколение нужно, чтобы старый хэндл не указал на новый ресурс,
//! который занял освободившийся слот. Это защита от use-after-free.

use std::marker::PhantomData;

#[derive(Debug)]
pub struct Handle<T> {
    index: u32,
    generation: u32,
    _marker: PhantomData<T>, // чтобы Handle<Mesh> и Handle<Texture> были разными типами
}

impl<T> Handle<T> {
    /// Создать новый хэндл (вызывается только хранилищем ресурсов)
    pub fn new(index: u32, generation: u32) -> Self {
        Self {
            index,
            generation,
            _marker: PhantomData,
        }
    }

    pub fn index(&self) -> u32 {
        self.index
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Проверка совпадения (индекс И поколение должны совпасть)
    pub fn is_same(&self, other: &Self) -> bool {
        self.index == other.index && self.generation == other.generation
    }
}

// Clone/Copy вручную, чтобы не требовать T: Clone
impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Handle<T> {}
