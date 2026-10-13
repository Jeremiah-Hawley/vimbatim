use std::{
    path::{Path, PathBuf},
    sync::mpsc::Sender,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnRequest {
    pub prompt: String,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub cwd: PathBuf,
    pub system_prompt_path: PathBuf,
    pub mcp_config_path: PathBuf,
    pub strict_mcp: bool,
    pub builtin_tools: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    SessionStarted(String),
    TextDelta(String),
    ToolStarted {
        id: String,
        name: String,
        summary: String,
    },
    ToolFinished {
        id: String,
        is_error: bool,
    },
    Done,
    Error(String),
}
pub trait TurnHandle: Send {
    fn cancel(&mut self);
}
pub trait AgentProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn models(&self) -> Vec<String>;
    fn locate(&self, override_path: Option<&Path>) -> Result<PathBuf, String>;
    fn start_turn(
        &self,
        cli: &Path,
        request: TurnRequest,
        events: Sender<AgentEvent>,
    ) -> Result<Box<dyn TurnHandle>, String>;
}
