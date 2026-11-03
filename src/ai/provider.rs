use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{mpsc::Sender, Arc, Mutex},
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
    /// Port and per-turn token of Vimbatim's local MCP server, if running.
    pub vimbatim: Option<(u16, String)>,
    /// MCP tool the CLI asks when a tool isn't pre-allowed.
    pub permission_tool: Option<String>,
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

struct Handle(Arc<Mutex<Child>>);
impl TurnHandle for Handle {
    fn cancel(&mut self) {
        if let Ok(mut c) = self.0.lock() {
            let _ = c.kill();
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.cancel()
    }
}
/// Runs an agent CLI for one turn, shared by every provider: writes `prompt`
/// to stdin, turns each stdout line into events with `parse`, and if the
/// stream ends without `Done` or `Error`, reports the tail of stderr.
pub fn spawn_streaming(
    mut cmd: Command,
    cli: &Path,
    prompt: &str,
    tx: Sender<AgentEvent>,
    mut parse: impl FnMut(&str) -> Vec<AgentEvent> + Send + 'static,
) -> Result<Box<dyn TurnHandle>, String> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", cli.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let stdout = child.stdout.take().ok_or("CLI stdout unavailable")?;
    let stderr = child.stderr.take().ok_or("CLI stderr unavailable")?;
    let child = Arc::new(Mutex::new(child));
    // Drain both pipes concurrently to avoid deadlock; stderr is retained for failed exits.
    let child2 = child.clone();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut tail = std::collections::VecDeque::with_capacity(2000);
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            tail.extend(&buf[..n]);
            while tail.len() > 2000 {
                tail.pop_front();
            }
        }
        let _ = err_tx
            .send(String::from_utf8_lossy(&tail.into_iter().collect::<Vec<_>>()).into_owned());
    });
    std::thread::spawn(move || {
        let mut terminal = false;
        // `lines` splits on LF only, which Pi's JSONL framing requires.
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            for e in parse(&line) {
                terminal |= matches!(e, AgentEvent::Done | AgentEvent::Error(_));
                if tx.send(e).is_err() {
                    return;
                }
            }
        }
        if let Ok(mut c) = child2.lock() {
            let _ = c.wait();
        }
        if !terminal {
            let e = err_rx.recv().unwrap_or_default();
            let e = e.trim();
            let msg = if e.is_empty() {
                "The agent stopped without a response.".into()
            } else {
                truncate_tail(e, 2000)
            };
            let _ = tx.send(AgentEvent::Error(msg));
        }
    });
    Ok(Box::new(Handle(child)))
}
fn truncate_tail(s: &str, max: usize) -> String {
    let start = s
        .char_indices()
        .find(|(i, _)| s.len() - i <= max)
        .map(|(i, _)| i)
        .unwrap_or(0);
    s[start..].to_string()
}
