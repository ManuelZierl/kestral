//! Native process launch and teardown. No JSON-RPC or protocol state.
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};

use super::{platform, ProcessTreeCleanupSupport};
use crate::errors::McpError;

pub(super) fn build_command(command: &str, args: &[&str]) -> Command {
    let mut built = Command::new(command);
    built
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Server logs stay visible in the host's console.
        .stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        // No flashing console window for the child on Windows.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        built.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        built.process_group(0);
    }
    built
}

pub(super) fn process_tree_cleanup_support() -> ProcessTreeCleanupSupport {
    #[cfg(windows)]
    {
        ProcessTreeCleanupSupport::WindowsJobObjectKillOnClose
    }
    #[cfg(unix)]
    {
        ProcessTreeCleanupSupport::UnixProcessGroupKill
    }
    #[cfg(not(any(unix, windows)))]
    {
        ProcessTreeCleanupSupport::Unsupported
    }
}

/// Everything one sandboxed process may reach. The platform launchers add only
/// their system runtime directories; anything else stays denied.
pub(super) struct SandboxLaunch<'a> {
    /// Who runs this process: part of its Windows package identity and of
    /// launch errors.
    pub(super) owner: &'a str,
    pub(super) command: &'a str,
    pub(super) args: &'a [&'a str],
    /// Read-only tree.
    pub(super) payload_dir: Option<&'a Path>,
    /// Individually readable host files outside the payload.
    pub(super) readable_files: &'a [PathBuf],
    /// Persistent writable tree and working directory. Without one, the
    /// process starts in its private scratch directory.
    pub(super) data_dir: Option<&'a Path>,
}

/// A native process confined by the platform's OS sandbox. Killing or dropping
/// it terminates its process tree.
pub struct SandboxedProcess {
    pub(super) stdin: Option<Box<dyn Write + Send>>,
    pub(super) stdout: Option<Box<dyn Read + Send>>,
    pub(super) stderr: Option<Box<dyn Read + Send>>,
    pub(super) process: BackendProcess,
}

impl SandboxedProcess {
    /// Launch an invocation-scoped worker script. It reads its package payload
    /// and the exact `runtime` executable, writes only private scratch space
    /// (`TMPDIR`/`TEMP`, also its working directory), and has no network. An
    /// unavailable sandbox is an error, never an ordinary launch.
    pub fn spawn_worker(
        owner: &str,
        runtime: &Path,
        worker: &Path,
        payload_dir: &Path,
    ) -> Result<Self, McpError> {
        let text = |path: &Path| {
            path.to_str().map(str::to_owned).ok_or_else(|| {
                McpError::Transport(format!("non-UTF-8 worker path: {}", path.display()))
            })
        };
        let (command, script) = (text(runtime)?, text(worker)?);
        platform::launch(&SandboxLaunch {
            owner,
            command: &command,
            args: &[&script],
            payload_dir: Some(payload_dir),
            readable_files: &[runtime.to_owned()],
            data_dir: None,
        })
    }

    #[cfg(unix)]
    pub(super) fn from_child(mut child: Child, scratch: Option<PrivateScratch>) -> Self {
        Self {
            stdin: child.stdin.take().map(|pipe| Box::new(pipe) as _),
            stdout: child.stdout.take().map(|pipe| Box::new(pipe) as _),
            stderr: child.stderr.take().map(|pipe| Box::new(pipe) as _),
            process: BackendProcess::Child { child, scratch },
        }
    }

    pub fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.stderr.take()
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.process.try_wait()
    }

    /// Terminate the process tree and reap its leader.
    pub fn kill(&mut self) {
        self.process.shutdown();
    }

    pub(super) fn into_process(mut self) -> BackendProcess {
        std::mem::replace(&mut self.process, BackendProcess::Terminated)
    }
}

impl Drop for SandboxedProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

pub(super) enum BackendProcess {
    Child {
        child: Child,
        /// Removed after the process tree has been killed.
        scratch: Option<PrivateScratch>,
        /// Closing the job ends the descendants of an ordinary child.
        #[cfg(windows)]
        job: std::os::windows::io::OwnedHandle,
    },
    #[cfg(windows)]
    AppContainer(platform::AppContainerProcess),
    Terminated,
}

impl BackendProcess {
    /// Take ownership of an ordinary, unsandboxed child.
    pub(super) fn ordinary(#[allow(unused_mut)] mut child: Child) -> Result<Self, McpError> {
        #[cfg(windows)]
        let job = platform::job_for(&child).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;
        Ok(Self::Child {
            child,
            scratch: None,
            #[cfg(windows)]
            job,
        })
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self {
            Self::Child { child, .. } => child.try_wait(),
            #[cfg(windows)]
            Self::AppContainer(process) => process.try_wait(),
            Self::Terminated => Err(io::Error::other("process was already terminated")),
        }
    }

    pub(super) fn shutdown(&mut self) {
        // Taking the process makes a repeated shutdown a no-op, so a reaped
        // process ID is never signalled twice.
        match std::mem::replace(self, Self::Terminated) {
            Self::Child {
                mut child,
                scratch,
                #[cfg(windows)]
                job,
            } => {
                #[cfg(windows)]
                drop(job);
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                #[cfg(not(unix))]
                let _ = child.kill();
                let _ = child.wait();
                drop(scratch);
            }
            #[cfg(windows)]
            Self::AppContainer(process) => drop(process),
            Self::Terminated => {}
        }
    }
}

/// An owner-only temporary directory deleted with the process that used it.
/// Linux needs none: its launcher mounts a private tmpfs instead.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub(super) struct PrivateScratch(PathBuf);

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
impl PrivateScratch {
    pub(super) fn create() -> io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};
        static NEXT: AtomicU64 = AtomicU64::new(0);

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "kestral-sandbox-{}-{}-{nanos:x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        #[allow(unused_mut)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // Fails when the name already exists, so nothing can be pre-planted.
        builder.create(&path)?;
        Ok(Self(path))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
