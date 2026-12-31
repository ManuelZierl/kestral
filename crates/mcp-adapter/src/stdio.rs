//! MCP stdio transport: newline-delimited JSON-RPC 2.0 over a child
//! process's stdin/stdout.
//!
//! Deliberately synchronous — the kernel's handler contract is synchronous
//! and the host runs handlers on blocking workers. One request in flight at
//! a time, no async runtime, no SDK dependency. A reader thread owns stdout
//! and forwards parsed messages over a channel so every wait has a real
//! timeout — a hung server fails the request, never the host.

mod process;
mod stderr;
pub use process::SandboxedProcess;
use process::{build_command, process_tree_cleanup_support, BackendProcess, SandboxLaunch};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
pub use stderr::StderrTail;

use serde_json::{json, Value};

use crate::errors::McpError;
use crate::transport::{McpTransport, RequestOptions};

// Exactly one OS sandbox launcher is compiled in. Each exposes `probe` and
// `launch`; `launch` fails rather than starting an unconfined process.
#[cfg_attr(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    path = "stdio/linux_sandbox.rs"
)]
#[cfg_attr(windows, path = "stdio/windows_sandbox.rs")]
#[cfg_attr(target_os = "macos", path = "stdio/macos_sandbox.rs")]
#[cfg_attr(
    not(any(
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ),
        windows,
        target_os = "macos"
    )),
    path = "stdio/unsupported_sandbox.rs"
)]
mod platform;

#[cfg(any(windows, target_os = "macos"))]
mod containment_probe;

/// How long a cancel probe can go unchecked while waiting on the channel.
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(100);
const WRITE_QUEUE_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Longest time a server that reports progress can take for one tool call.
const MAX_PROGRESS_TIME: Duration = Duration::from_secs(10 * 60);
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);
/// A cancelled caller waits at most this long for the announcement to be sent.
const CANCEL_ANNOUNCE_TIMEOUT: Duration = Duration::from_secs(1);

/// Depth of the reader thread's response queue.
///
/// Only one request is ever in flight, so a healthy server keeps this near
/// empty. A server that answers late — after its request already timed out —
/// leaves messages nothing will ever consume, so the queue is bounded instead
/// of growing for the life of the connection.
const INCOMING_QUEUE_LIMIT: usize = 4;
const OUTGOING_QUEUE_LIMIT: usize = 8;

enum IncomingMessage {
    Message(Value),
    ProtocolError(String),
    TransportError(String),
}

struct WriteRequest {
    bytes: Vec<u8>,
    completion: mpsc::SyncSender<Result<(), String>>,
}

/// Launch policy for a native backend process.
///
/// `Unsandboxed` provides process-tree cleanup and environment minimization,
/// but makes no claim of filesystem or network sandboxing. `Sandboxed` is a
/// request for deny-by-default filesystem and network policy; only the
/// dedicated platform launcher may satisfy that request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeBackendLaunchPolicy {
    Unsandboxed,
    Sandboxed(NativeBackendSandboxRequest),
}

/// The filesystem/network policy a native backend wants to run under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeBackendSandboxRequest {
    pub filesystem: NativeBackendFilesystemPolicy,
    pub network: NativeBackendNetworkPolicy,
}

impl NativeBackendSandboxRequest {
    /// Read-only payload plus writable app data, with deny-by-default network.
    pub const fn deny_by_default_filesystem_and_network() -> Self {
        Self {
            filesystem: NativeBackendFilesystemPolicy::ReadOnlyPayloadAndReadWriteAppData,
            network: NativeBackendNetworkPolicy::DenyByDefault,
        }
    }

    const fn filesystem_label(self) -> &'static str {
        match self.filesystem {
            NativeBackendFilesystemPolicy::ReadOnlyPayloadAndReadWriteAppData => {
                "read-only payload + read-write app data"
            }
        }
    }

    const fn network_label(self) -> &'static str {
        match self.network {
            NativeBackendNetworkPolicy::DenyByDefault => "deny-by-default network",
        }
    }
}

/// The intended filesystem split for a sandboxed native backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeBackendFilesystemPolicy {
    ReadOnlyPayloadAndReadWriteAppData,
}

/// The intended network policy for a sandboxed native backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeBackendNetworkPolicy {
    DenyByDefault,
}

/// Typed support probe for the current platform and dependency set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeBackendSandboxSupport {
    pub filesystem: SandboxFeatureSupport,
    pub network: SandboxFeatureSupport,
    pub process_cleanup: ProcessTreeCleanupSupport,
}

/// A single sandbox dimension: either genuinely supported, or unsupported
/// with an explicit reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxFeatureSupport {
    Supported,
    Unsupported { reason: &'static str },
}

impl SandboxFeatureSupport {
    pub const fn is_supported(self) -> bool {
        matches!(self, Self::Supported)
    }

    pub const fn reason(self) -> Option<&'static str> {
        match self {
            Self::Supported => None,
            Self::Unsupported { reason } => Some(reason),
        }
    }
}

/// Process cleanup used by the ordinary (unsandboxed) launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessTreeCleanupSupport {
    #[cfg(windows)]
    WindowsJobObjectKillOnClose,
    #[cfg(unix)]
    UnixProcessGroupKill,
    #[cfg(not(any(unix, windows)))]
    Unsupported,
}

/// Probe the current platform and dependencies for native backend sandboxing.
///
/// The probe starts a real process under the launch policy. A successful probe
/// does not override errors in a particular package launch.
pub fn native_backend_sandbox_support() -> NativeBackendSandboxSupport {
    let feature = match platform::probe() {
        Ok(()) => SandboxFeatureSupport::Supported,
        Err(reason) => SandboxFeatureSupport::Unsupported { reason },
    };
    // One launcher enforces both dimensions, so neither is ever claimed alone.
    NativeBackendSandboxSupport {
        filesystem: feature,
        network: feature,
        process_cleanup: process_tree_cleanup_support(),
    }
}

impl NativeBackendSandboxSupport {
    pub fn supports_sandboxed_execution(self) -> bool {
        self.filesystem.is_supported() && self.network.is_supported()
    }
}

/// A running MCP server reached over stdio. Dropping (or shutting down) the
/// transport kills the child process.
pub struct StdioTransport {
    process: Mutex<Option<BackendProcess>>,
    outgoing: Mutex<Option<mpsc::SyncSender<WriteRequest>>>,
    incoming: Mutex<mpsc::Receiver<IncomingMessage>>,
    next_request_id: AtomicU64,
    stderr: StderrTail,
}

impl StdioTransport {
    /// Launch `command args…` and wire up the message pump. No MCP handshake
    /// happens here — that is [`crate::client::McpClient::connect`]'s job.
    pub fn spawn(command: &str, args: &[&str]) -> Result<Self, McpError> {
        Self::spawn_in(command, args, None)
    }

    /// Like [`Self::spawn`], but runs the child in `working_dir`. Packaged app
    /// backends need this so relative script paths and data files resolve
    /// against the app's payload directory rather than the host's cwd.
    pub fn spawn_in(
        command: &str,
        args: &[&str],
        working_dir: Option<&Path>,
    ) -> Result<Self, McpError> {
        let mut command_builder = build_command(command, args);
        if let Some(dir) = working_dir {
            command_builder.current_dir(dir);
        }
        Self::spawn_command(command, command_builder, true)
    }

    /// The last lines the server wrote to standard error, for diagnosing a
    /// failed launch or handshake. The handle outlives the transport.
    pub fn stderr_tail(&self) -> StderrTail {
        self.stderr.clone()
    }

    /// Launch a packaged backend with no inherited environment except the
    /// explicit allowlist. This limits accidental credential disclosure; it is
    /// an unsandboxed contract, not an OS filesystem or network sandbox.
    pub fn spawn_in_isolated(
        command: &str,
        args: &[&str],
        working_dir: &Path,
        environment: &[(&str, &str)],
    ) -> Result<Self, McpError> {
        Self::spawn_with_policy(
            command,
            args,
            Some(working_dir),
            environment,
            NativeBackendLaunchPolicy::Unsandboxed,
        )
    }

    /// Launch a packaged backend with the platform's OS isolation. Unsupported
    /// environments never fall back to an ordinary package process.
    pub fn spawn_sandboxed(
        app_id: &str,
        command: &str,
        args: &[&str],
        payload_dir: &Path,
        data_dir: &Path,
    ) -> Result<Self, McpError> {
        // Interpreters often live outside the system directories, so the
        // resolved executable itself becomes readable. The Linux launcher does
        // this where it is needed.
        let readable_files = if cfg!(target_os = "linux") {
            Vec::new()
        } else {
            vec![PathBuf::from(command)]
        };
        Self::from_sandboxed(platform::launch(&SandboxLaunch {
            owner: app_id,
            command,
            args,
            payload_dir: Some(payload_dir),
            readable_files: &readable_files,
            data_dir: Some(data_dir),
        })?)
    }

    /// Launch a configured stdio server with deny-by-default network and a
    /// read-only view of its explicitly referenced files. Unlike packaged
    /// backends, configured servers have no payload directory, so absolute
    /// executable/script paths are made readable individually by the platform
    /// launcher.
    pub fn spawn_sandboxed_stdio(
        command: &str,
        args: &[&str],
        data_dir: &Path,
    ) -> Result<Self, McpError> {
        let command = resolve_stdio_command(command)?;
        Self::from_sandboxed(platform::launch(&SandboxLaunch {
            owner: "mcp-stdio",
            command: &command,
            args,
            payload_dir: None,
            readable_files: &stdio_files(&command, args)?,
            data_dir: Some(data_dir),
        })?)
    }

    /// Request a native launch policy. `Sandboxed` is fail-closed: unsupported
    /// filesystem/network capabilities refuse before any child process starts.
    pub fn spawn_with_policy(
        command: &str,
        args: &[&str],
        working_dir: Option<&Path>,
        environment: &[(&str, &str)],
        policy: NativeBackendLaunchPolicy,
    ) -> Result<Self, McpError> {
        if let NativeBackendLaunchPolicy::Sandboxed(request) = policy {
            return Err(McpError::Transport(format!(
                "native sandboxed backend launch requires a dedicated launcher; this launch path is unsandboxed (filesystem={}, network={})",
                request.filesystem_label(),
                request.network_label(),
            )));
        }

        let mut command_builder = build_command(command, args);
        if let Some(dir) = working_dir {
            command_builder.current_dir(dir);
        }
        command_builder.env_clear();
        for name in ["PATH", "SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command_builder.env(name, value);
            }
        }
        command_builder.envs(environment.iter().copied());
        Self::spawn_command(command, command_builder, true)
    }

    /// `forward_stderr` repeats the server's log on the host console. Sandboxed
    /// servers stay off the console; only their tail is kept.
    fn spawn_command(
        command: &str,
        mut command_builder: Command,
        forward_stderr: bool,
    ) -> Result<Self, McpError> {
        command_builder.stderr(Stdio::piped());
        let mut child = command_builder.spawn().map_err(|error| {
            McpError::Transport(format!("failed to spawn '{command}': {error}"))
        })?;
        let stdin: Box<dyn Write + Send> = Box::new(child.stdin.take().expect("stdin is piped"));
        let stdout: Box<dyn Read + Send> = Box::new(child.stdout.take().expect("stdout is piped"));
        let stderr = StderrTail::drain(
            child.stderr.take().expect("stderr is piped"),
            forward_stderr,
        );
        let process = BackendProcess::ordinary(child)?;
        let outgoing = spawn_writer_thread(stdin);

        // The reader thread owns stdout: responses go to the channel,
        // server-initiated pings are answered inline, notifications and
        // anything unexpected are dropped. It ends when the pipe closes.
        let (sender, receiver) = mpsc::sync_channel::<IncomingMessage>(INCOMING_QUEUE_LIMIT);
        spawn_reader_thread(stdout, outgoing.clone(), sender);

        Ok(Self {
            process: Mutex::new(Some(process)),
            outgoing: Mutex::new(Some(outgoing)),
            incoming: Mutex::new(receiver),
            next_request_id: AtomicU64::new(1),
            stderr,
        })
    }

    fn from_sandboxed(mut sandboxed: SandboxedProcess) -> Result<Self, McpError> {
        let missing = || McpError::Transport("sandboxed process has no standard streams".into());
        let outgoing = spawn_writer_thread(sandboxed.take_stdin().ok_or_else(missing)?);
        let (sender, receiver) = mpsc::sync_channel::<IncomingMessage>(INCOMING_QUEUE_LIMIT);
        spawn_reader_thread(
            sandboxed.take_stdout().ok_or_else(missing)?,
            outgoing.clone(),
            sender,
        );
        let stderr = StderrTail::drain(sandboxed.take_stderr().ok_or_else(missing)?, false);
        Ok(Self {
            process: Mutex::new(Some(sandboxed.into_process())),
            outgoing: Mutex::new(Some(outgoing)),
            incoming: Mutex::new(receiver),
            next_request_id: AtomicU64::new(1),
            stderr,
        })
    }

    fn send_until(
        &self,
        message: Value,
        method: &str,
        options: &RequestOptions,
        deadline: Instant,
    ) -> Result<(), McpError> {
        let mut bytes = serde_json::to_vec(&message)
            .map_err(|error| McpError::Protocol(format!("serialize JSON-RPC message: {error}")))?;
        if bytes.len() > crate::transport::MAX_OUTBOUND_BYTES {
            return Err(McpError::Protocol(format!(
                "outbound JSON-RPC message exceeded {} bytes",
                crate::transport::MAX_OUTBOUND_BYTES
            )));
        }
        bytes.push(b'\n');
        let outgoing = self
            .outgoing
            .lock()
            .map_err(|_| McpError::Transport("stdio transport poisoned".into()))?
            .clone()
            .ok_or_else(|| McpError::Transport("stdio transport closed".into()))?;
        let (completion, completed) = mpsc::sync_channel(1);
        let mut request = WriteRequest { bytes, completion };
        loop {
            if options.is_cancelled() {
                self.shutdown();
                return Err(McpError::Cancelled);
            }
            if Instant::now() >= deadline {
                self.shutdown();
                return Err(McpError::Timeout {
                    method: method.to_string(),
                    timeout: options.timeout,
                });
            }
            match outgoing.try_send(request) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Full(returned)) => {
                    request = returned;
                    std::thread::sleep(WRITE_QUEUE_POLL_INTERVAL);
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err(McpError::Transport("stdio transport closed".into()))
                }
            }
        }
        loop {
            if options.is_cancelled() {
                self.shutdown();
                return Err(McpError::Cancelled);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                self.shutdown();
                return Err(McpError::Timeout {
                    method: method.to_string(),
                    timeout: options.timeout,
                });
            };
            match completed.recv_timeout(remaining.min(CANCEL_POLL_INTERVAL)) {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(error)) => {
                    return Err(McpError::Transport(format!(
                        "MCP server unreachable: {error}"
                    )))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(McpError::Transport("stdio writer stopped".into()))
                }
            }
        }
    }
}

impl StdioTransport {
    fn notify_within(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<(), McpError> {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if !params.is_null() {
            message["params"] = params;
        }
        let options = RequestOptions::with_timeout(timeout);
        self.send_until(message, method, &options, Instant::now() + timeout)
    }
}

impl McpTransport for StdioTransport {
    fn request(
        &self,
        method: &str,
        mut params: Value,
        options: &RequestOptions,
    ) -> Result<Value, McpError> {
        if options.is_cancelled() {
            return Err(McpError::Cancelled);
        }
        // One request in flight at a time (this transport's contract). Hold
        // the receiver lock across the whole request — id allocation, send,
        // and response consumption — so two concurrent callers can never send
        // before either owns the receiver and then read/discard each other's
        // valid responses. `McpTransport: Send + Sync` makes concurrent calls
        // type-legal, so the serialization must be enforced here.
        let incoming = self
            .incoming
            .lock()
            .map_err(|_| McpError::Transport("stdio transport poisoned".into()))?;
        let started = Instant::now();
        let mut deadline =
            started
                .checked_add(options.timeout)
                .ok_or_else(|| McpError::Timeout {
                    method: method.to_string(),
                    timeout: options.timeout,
                })?;
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        if method == "tools/call" {
            params["_meta"]["progressToken"] = request_id.into();
        }
        self.send_until(
            json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "method": method,
                "params": params,
            }),
            method,
            options,
            deadline,
        )?;
        loop {
            if options.is_cancelled() {
                // Best effort, so the server can stop working on the request
                // instead of refusing the next one as busy.
                let _ = self.notify_within(
                    "notifications/cancelled",
                    json!({"requestId": request_id, "reason": "client cancelled"}),
                    CANCEL_ANNOUNCE_TIMEOUT,
                );
                return Err(McpError::Cancelled);
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| McpError::Timeout {
                    method: method.to_string(),
                    timeout: options.timeout,
                })?;
            // Wait in short slices so a cancel probe is honored promptly
            // even while the server stays silent.
            let message = match incoming.recv_timeout(remaining.min(CANCEL_POLL_INTERVAL)) {
                Ok(IncomingMessage::Message(message)) => message,
                Ok(IncomingMessage::ProtocolError(error)) => {
                    drop(incoming);
                    self.shutdown();
                    return Err(McpError::Protocol(error));
                }
                Ok(IncomingMessage::TransportError(error)) => {
                    drop(incoming);
                    self.shutdown();
                    return Err(McpError::Transport(error));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(McpError::Transport(format!(
                        "MCP server stopped answering during '{method}'"
                    )))
                }
            };
            if message["method"] == "notifications/progress"
                && message["params"]["progressToken"] == request_id
            {
                // It is still working, so the wait starts again.
                deadline = (Instant::now() + options.timeout).min(started + MAX_PROGRESS_TIME);
                continue;
            }
            if message.get("id").and_then(Value::as_u64) != Some(request_id) {
                continue; // stale response to an abandoned request
            }
            return crate::protocol::extract_result_or_server_error(&message);
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), McpError> {
        self.notify_within(method, params, NOTIFY_TIMEOUT)
    }

    fn shutdown(&self) {
        if let Ok(mut process) = self.process.lock() {
            if let Some(mut process) = process.take() {
                process.shutdown();
            }
        }
        if let Ok(mut outgoing) = self.outgoing.lock() {
            let _ = outgoing.take();
        }
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Spawns the reader thread that owns `stdout` for a stdio backend: responses
/// go to `sender`, server-initiated pings are answered inline over
/// `ping_stdin`, progress reports are passed on, and other notifications and
/// anything unexpected are dropped. Ends
/// when the pipe closes. Shared by the plain-child and sandboxed launch paths.
fn spawn_reader_thread(
    stdout: impl Read + Send + 'static,
    ping_outgoing: mpsc::SyncSender<WriteRequest>,
    sender: mpsc::SyncSender<IncomingMessage>,
) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        // A read error here includes the oversized-message case, which ends
        // the transport rather than letting one server grow host memory
        // without bound.
        loop {
            let line = match crate::transport::read_line_capped(&mut reader) {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(error) => {
                    let terminal = if error.kind() == std::io::ErrorKind::InvalidData {
                        IncomingMessage::ProtocolError(error.to_string())
                    } else {
                        IncomingMessage::TransportError(format!(
                            "MCP stdout reader failed: {error}"
                        ))
                    };
                    let _ = sender.send(terminal);
                    break;
                }
            };
            let message = match serde_json::from_str::<Value>(&line) {
                Ok(message) => message,
                Err(error) => {
                    let _ = sender.send(IncomingMessage::ProtocolError(format!(
                        "MCP server emitted malformed JSON: {error}"
                    )));
                    break;
                }
            };
            if message.get("method").and_then(Value::as_str) == Some("ping") {
                if let Some(id) = message.get("id") {
                    let pong = json!({"jsonrpc": "2.0", "id": id, "result": {}});
                    if let Ok(mut bytes) = serde_json::to_vec(&pong) {
                        bytes.push(b'\n');
                        let (completion, _) = mpsc::sync_channel(1);
                        let _ = ping_outgoing.try_send(WriteRequest { bytes, completion });
                    }
                }
                continue;
            }
            let answer = message.get("id").is_some() && message.get("method").is_none();
            // A full queue shows that the server is alive just as well.
            if message["method"] == "notifications/progress" {
                let _ = sender.try_send(IncomingMessage::Message(message));
            } else if answer && sender.send(IncomingMessage::Message(message)).is_err() {
                break; // transport gone
            }
        }
    });
}

fn spawn_writer_thread(mut writer: Box<dyn Write + Send>) -> mpsc::SyncSender<WriteRequest> {
    let (sender, receiver) = mpsc::sync_channel::<WriteRequest>(OUTGOING_QUEUE_LIMIT);
    std::thread::spawn(move || {
        while let Ok(request) = receiver.recv() {
            let result = writer
                .write_all(&request.bytes)
                .and_then(|()| writer.flush())
                .map_err(|error| error.to_string());
            let failed = result.is_err();
            let _ = request.completion.send(result);
            if failed {
                break;
            }
        }
    });
    sender
}

/// A `node` invocation for an .mjs server script, the common case for
/// JavaScript/TypeScript app authors.
pub fn spawn_node_server(script: &Path) -> Result<StdioTransport, McpError> {
    let script = script
        .to_str()
        .ok_or_else(|| McpError::Transport(format!("non-UTF-8 script path: {script:?}")))?;
    StdioTransport::spawn("node", &[script])
}

/// Linux looks bare names up inside the sandbox. The other launchers need the
/// host path up front because they grant access to that exact file.
fn resolve_stdio_command(command: &str) -> Result<String, McpError> {
    if cfg!(target_os = "linux") || Path::new(command).is_absolute() {
        return Ok(command.to_owned());
    }
    let mut names = vec![command.to_owned()];
    if cfg!(windows) && Path::new(command).extension().is_none() {
        names.insert(0, format!("{command}.exe"));
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|directory| directory.is_absolute())
        .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
        .find(|candidate| candidate.is_file())
        .and_then(|path| path.to_str().map(str::to_owned))
        .ok_or_else(|| {
            McpError::Transport(format!("sandboxed command not found on PATH: {command}"))
        })
}

/// The host files a configured server names, and nothing else.
fn stdio_files(command: &str, args: &[&str]) -> Result<Vec<PathBuf>, McpError> {
    let mut files = Vec::new();
    if Path::new(command).is_absolute() {
        files.push(checked_stdio_file(Path::new(command))?);
    }
    for argument in args {
        let path = Path::new(argument);
        if path.is_absolute() && path.exists() {
            files.push(checked_stdio_file(path)?);
        } else if !path.is_absolute() && !argument.starts_with('-') {
            return Err(McpError::Transport(
                "sandboxed MCP stdio server requires absolute script and asset paths".into(),
            ));
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

fn checked_stdio_file(path: &Path) -> Result<PathBuf, McpError> {
    let target = std::fs::metadata(path)
        .map_err(|error| McpError::Transport(format!("resolve MCP stdio path: {error}")))?;
    if !target.is_file() {
        return Err(McpError::Transport(format!(
            "sandboxed MCP stdio path is not a regular file: {}",
            path.display()
        )));
    }
    Ok(path.to_owned())
}

#[cfg(test)]
mod tests;
