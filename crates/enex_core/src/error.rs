//! Единый тип ошибок движка.
//! Пока минимальный, будем расширять по мере появления подсистем.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum EnexError {
    #[error("Ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),

    #[error("Ошибка платформы/окна: {0}")]
    Platform(String),

    #[error("Ошибка рендера: {0}")]
    Render(String),

    #[error("Неизвестная ошибка: {0}")]
    Other(String),
}

/// Удобный алиас Result для всего движка
pub type Result<T> = std::result::Result<T, EnexError>;
