use crate::ai::tools::ToolRegistry;
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{channel, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct ToolRequest {
    pub name: String,
    pub args: Value,
    pub generation: u64,
    pub reply: Sender<Result<String, String>>,
}
pub struct McpServer {
    pub port: u16,
    current_token: Arc<Mutex<String>>,
    active_generation: Arc<AtomicU64>,
    allow_edits: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl McpServer {
    pub fn start(
        registry: Arc<ToolRegistry>,
        allow_edits: bool,
        calls: Sender<ToolRequest>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let token = random_token()?;
        let stop = Arc::new(AtomicBool::new(false));
        let allow = Arc::new(AtomicBool::new(allow_edits));
        let current_token = Arc::new(Mutex::new(token.clone()));
        let active_generation = Arc::new(AtomicU64::new(0));
        let (st, al, tok, gen) = (
            stop.clone(),
            allow.clone(),
            current_token.clone(),
            active_generation.clone(),
        );
        let thread = thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        // Windows hands out accepted sockets that inherit the
                        // listener's non-blocking mode, so a request still in
                        // flight would read as WouldBlock and get dropped.
                        if s.set_nonblocking(false).is_err() {
                            continue;
                        }
                        let registry = registry.clone();
                        let calls = calls.clone();
                        let allow = al.clone();
                        let token = tok.clone();
                        let generation = gen.clone();
                        thread::spawn(move || {
                            let _ = serve(s, &registry, &calls, &allow, &token, &generation);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(15))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            port,
            current_token,
            active_generation,
            allow_edits: allow,
            stop,
            thread: Some(thread),
        })
    }
    pub fn set_allow_edits(&self, on: bool) {
        self.allow_edits.store(on, Ordering::Relaxed)
    }
    pub fn begin_turn(&self, generation: u64) -> std::io::Result<String> {
        let token = random_token()?;
        *self.current_token.lock().unwrap() = token.clone();
        self.active_generation.store(generation, Ordering::Release);
        Ok(token)
    }
    pub fn end_turn(&self) {
        self.active_generation.store(0, Ordering::Release);
        if let Ok(token) = random_token() {
            *self.current_token.lock().unwrap() = token;
        }
    }
}
impl Drop for McpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
#[cfg(unix)]
fn random_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
#[cfg(windows)]
fn random_token() -> std::io::Result<String> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            algorithm: *mut std::ffi::c_void,
            buffer: *mut u8,
            length: u32,
            flags: u32,
        ) -> i32;
    }
    let mut bytes = [0u8; 16];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            2,
        )
    };
    if status < 0 {
        return Err(std::io::Error::other(format!(
            "BCryptGenRandom failed: {status}"
        )));
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn send(mut s: TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    };
    let _=write!(s,"HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
}
fn rpc(
    v: Value,
    reg: &ToolRegistry,
    calls: &Sender<ToolRequest>,
    allow: &AtomicBool,
    generation: u64,
) -> (u16, String) {
    let id = v.get("id").cloned();
    let method = v["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => {
            json!({"protocolVersion":v["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),"capabilities":{"tools":{}},"serverInfo":{"name":"vimbatim","version":env!("CARGO_PKG_VERSION")}})
        }
        "notifications/initialized" => return (202, String::new()),
        "ping" => json!({}),
        "tools/list" => json!({"tools":reg.list_json(allow.load(Ordering::Relaxed))}),
        "tools/call" => {
            let name = v["params"]["name"].as_str().unwrap_or("");
            let args = v["params"]["arguments"].clone();
            let Some(tool) = reg.get(name) else {
                return(200,json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":format!("Unknown tool: {name}")}],"isError":true}}).to_string());
            };
            if tool.is_edit() && !allow.load(Ordering::Relaxed) {
                return(200,json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"Document editing is turned off in AI settings."}],"isError":true}}).to_string());
            }
            let (tx, rx) = channel();
            if calls
                .send(ToolRequest {
                    name: name.into(),
                    args,
                    generation,
                    reply: tx,
                })
                .is_err()
            {
                Err("Tool handler is unavailable".to_string())
            } else {
                rx.recv()
                    .unwrap_or_else(|_| Err("Tool handler stopped before replying".into()))
            }
            .map(|text| json!({"content":[{"type":"text","text":text}],"isError":false}))
            .unwrap_or_else(|e| json!({"content":[{"type":"text","text":e}],"isError":true}))
        }
        _ => return (
            200,
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                .to_string(),
        ),
    };
    if id.is_none() {
        return (202, String::new());
    }
    (
        200,
        json!({"jsonrpc":"2.0","id":id,"result":result}).to_string(),
    )
}
fn serve(
    mut stream: TcpStream,
    reg: &ToolRegistry,
    calls: &Sender<ToolRequest>,
    allow: &AtomicBool,
    token: &Mutex<String>,
    active_generation: &AtomicU64,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    let hend = loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            send(stream, 400, "");
            return Ok(());
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > 16384 {
            send(stream, 400, "");
            return Ok(());
        }
        if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..hend]);
    let mut lines = headers.lines();
    let mut parts = lines.next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("");
    let (mut len, mut auth) = (None, String::new());
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse::<usize>().ok()
            }
            if k.eq_ignore_ascii_case("authorization") {
                auth = v.trim().strip_prefix("Bearer ").unwrap_or("").to_string()
            }
        }
    }
    if method.is_empty() || path.is_empty() || version != "HTTP/1.1" {
        send(stream, 400, "");
        return Ok(());
    }
    let (authenticated, generation) = token
        .lock()
        .map(|t| (*t == auth, active_generation.load(Ordering::Acquire)))
        .unwrap_or((false, 0));
    if !authenticated {
        send(stream, 401, "");
        return Ok(());
    }
    if method != "POST" {
        send(stream, 405, "");
        return Ok(());
    }
    if path != "/mcp" {
        send(stream, 404, "");
        return Ok(());
    }
    let Some(len) = len else {
        send(stream, 400, "");
        return Ok(());
    };
    if len > 1_000_000 {
        send(stream, 413, "");
        return Ok(());
    }
    while bytes.len() < hend + len {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            send(stream, 400, "");
            return Ok(());
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > hend + len {
            bytes.truncate(hend + len)
        }
    }
    let Ok(v) = serde_json::from_slice::<Value>(&bytes[hend..hend + len]) else {
        send(stream, 400, "");
        return Ok(());
    };
    if generation == 0 {
        send(stream, 401, "");
        return Ok(());
    }
    let (status, body) = rpc(v, reg, calls, allow, generation);
    send(stream, status, &body);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        sync::mpsc::channel,
    };
    fn post(s: &McpServer, token: &str, body: &str) -> (u16, String) {
        let mut c = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        write!(c,"POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let mut response = String::new();
        c.read_to_string(&mut response).unwrap();
        let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = response.split_once("\r\n\r\n").unwrap().1.to_owned();
        (status, body)
    }
    #[test]
    fn tags_calls_with_the_authenticated_turn_generation() {
        let (tx, rx) = channel();
        let server = McpServer::start(Arc::new(ToolRegistry::standard()), false, tx).unwrap();
        let token = server.begin_turn(17).unwrap();
        let port = server.port;
        let thread_token = token.clone();
        let client = thread::spawn(move || {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_document","arguments":{"document":"missing"}}}"#;
            write!(c,"POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {thread_token}\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            let mut response = String::new();
            c.read_to_string(&mut response).unwrap();
            response
        });
        let request = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(request.generation, 17);
        request.reply.send(Err("stale".into())).unwrap();
        assert!(client.join().unwrap().contains("HTTP/1.1 200"));
        server.end_turn();
        assert_eq!(
            post(
                &server,
                &token,
                r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#
            )
            .0,
            401
        );
    }

    #[test]
    fn authenticates_and_answers_initialize() {
        let (tx, _rx) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), false, tx).unwrap();
        assert_eq!(post(&s, "wrong", "{}").0, 401);
        let token = s.begin_turn(1).unwrap();
        assert_eq!(token.len(), 32);
        let (status, body) = post(
            &s,
            &token,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        );
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
        s.end_turn();
        assert_eq!(
            post(&s, &token, r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).0,
            401
        );
        let next = s.begin_turn(2).unwrap();
        assert_ne!(next, token);
        assert_eq!(
            post(&s, &token, r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#).0,
            401
        );
    }

    fn raw(port: u16, request: &str) -> (u16, String) {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        c.read_to_string(&mut response).unwrap();
        let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, response)
    }
    #[test]
    fn server_tokens_and_ports_are_unique() {
        let (tx, _) = channel();
        let a = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let (tx, _) = channel();
        let b = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        assert_ne!(a.begin_turn(1).unwrap(), b.begin_turn(1).unwrap());
        assert_ne!(a.port, b.port);
    }
    #[test]
    fn missing_and_wrong_tokens_never_reach_the_tool_queue() {
        let (tx, rx) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_document","arguments":{}}}"#;
        let request = |auth: &str| {
            format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        assert_eq!(raw(s.port, &request("")).0, 401);
        assert_eq!(
            raw(s.port, &request("Authorization: Bearer wrong\r\n")).0,
            401
        );
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn malformed_method_path_body_and_oversized_requests_are_refused() {
        let (tx, rx) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let token = s.begin_turn(1).unwrap();
        let auth = format!("Authorization: Bearer {token}\r\n");
        assert_eq!(
            raw(s.port, &format!("GET /mcp HTTP/1.1\r\n{auth}\r\n")).0,
            405
        );
        assert_eq!(
            raw(
                s.port,
                &format!("POST /other HTTP/1.1\r\n{auth}Content-Length: 2\r\n\r\n{{}}")
            )
            .0,
            404
        );
        assert_eq!(
            raw(
                s.port,
                &format!("POST /mcp HTTP/1.1\r\n{auth}Content-Length: 1000001\r\n\r\n")
            )
            .0,
            413
        );
        assert_eq!(post(&s, &token, "not-json").0, 400);
        assert_eq!(raw(s.port, "garbage\r\n\r\n").0, 400);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn notifications_return_empty_accepted_status() {
        let (tx, _) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let token = s.begin_turn(1).unwrap();
        let (status, body) = post(
            &s,
            &token,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert_eq!(status, 202);
        assert!(body.is_empty());
    }
    #[test]
    fn tool_list_tracks_edit_permission_live() {
        let (tx, _) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let token = s.begin_turn(1).unwrap();
        let count = || {
            serde_json::from_str::<Value>(
                &post(
                    &s,
                    &token,
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                )
                .1,
            )
            .unwrap()["result"]["tools"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(count(), 13);
        s.set_allow_edits(false);
        assert_eq!(count(), 8);
    }
    #[test]
    fn tool_calls_forward_args_and_return_ui_reply() {
        let (tx, rx) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let token = s.begin_turn(2).unwrap();
        let port = s.port;
        let client_token = token.clone();
        let client = thread::spawn(move || {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_document","arguments":{"document":"x"}}}"#;
            write!(c,"POST /mcp HTTP/1.1\r\nAuthorization: Bearer {client_token}\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            out
        });
        let req = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(req.name, "read_document");
        assert_eq!(req.args["document"], "x");
        req.reply.send(Ok("found".into())).unwrap();
        assert!(client.join().unwrap().contains("found"));
    }
    #[test]
    fn failed_tool_reply_is_a_tool_error_result() {
        let (tx, rx) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let token = s.begin_turn(1).unwrap();
        let p = thread::spawn(move || {
            rx.recv()
                .unwrap()
                .reply
                .send(Err("missing paragraph".into()))
                .unwrap()
        });
        let (_, body) = post(
            &s,
            &token,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_document","arguments":{}}}"#,
        );
        p.join().unwrap();
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], true);
        assert_eq!(v["result"]["content"][0]["text"], "missing paragraph");
    }
    #[test]
    fn edit_calls_are_rejected_before_they_reach_the_queue() {
        let (tx, rx) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), false, tx).unwrap();
        let token = s.begin_turn(1).unwrap();
        let (_, body) = post(
            &s,
            &token,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"replace_text","arguments":{}}}"#,
        );
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], true);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn unknown_tool_method_and_disconnected_handler_return_errors() {
        let (tx, rx) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let token = s.begin_turn(1).unwrap();
        let (_, body) = post(
            &s,
            &token,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"unknown","arguments":{}}}"#,
        );
        assert!(
            serde_json::from_str::<Value>(&body).unwrap()["result"]["isError"]
                .as_bool()
                .unwrap()
        );
        let (_, body) = post(
            &s,
            &token,
            r#"{"jsonrpc":"2.0","id":2,"method":"resources/list"}"#,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"]["code"],
            -32601
        );
        drop(rx);
    }
    #[test]
    fn dropping_server_closes_its_listener() {
        let (tx, _) = channel();
        let s = McpServer::start(Arc::new(ToolRegistry::standard()), true, tx).unwrap();
        let port = s.port;
        drop(s);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}
