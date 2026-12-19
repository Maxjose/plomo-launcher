use serde::{Serialize, Serializer};

/// Error type shared by every backend module. It reaches the web interface as a plain string.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Error de disco: {0}")]
    Io(#[from] std::io::Error),
    #[error("Datos no válidos: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Tauri(#[from] tauri::Error),
    #[error("{0}")]
    Message(String),
}

impl AppError {
    pub fn msg(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;
