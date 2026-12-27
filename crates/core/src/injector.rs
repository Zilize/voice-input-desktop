use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WindowHandle(pub isize);

impl WindowHandle {
    pub fn is_valid(self) -> bool {
        self.0 != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InjectOutcome {
    Injected,
    CopiedFallback { reason: String },
}

#[derive(Debug, Error)]
pub enum InjectError {
    #[error("剪贴板访问失败: {0}")]
    Clipboard(String),
    #[error("模拟粘贴输入失败: {0}")]
    SendInput(String),
}

#[async_trait]
pub trait TextInjector: Send + Sync {
    async fn inject(
        &self,
        target_hwnd: WindowHandle,
        text: &str,
    ) -> Result<InjectOutcome, InjectError>;

    async fn copy_to_clipboard(&self, text: &str) -> Result<(), InjectError>;
}
