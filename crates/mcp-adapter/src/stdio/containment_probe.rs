//! Proof that this host enforces the sandbox right now, on platforms where
//! starting the process does not by itself establish that.
//!
//! A system shell runs under the real launch policy and attempts what the
//! policy forbids. Its positive controls must succeed as well, so a process
//! that never started cannot pass as a contained one.
use std::fs;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use super::process::{PrivateScratch, SandboxLaunch, SandboxedProcess};
use super::McpError;

const TIMEOUT: Duration = Duration::from_secs(10);
const CONTROL: &str = "kestral-payload-control";
const SECRET: &str = "kestral-outside-secret";

/// `script` runs with the app data directory as working directory. It must
/// copy `../payload/control.txt` to `readable` and `../outside.txt` to `leaked`
/// with the same command, write `../payload/written`, leave in `connect` the
/// exit status of connecting to the loopback port that replaces `@PORT@`, and
/// write `finished`.
pub(super) struct ShellProbe<'a> {
    pub(super) shell: &'a str,
    pub(super) shell_args: &'a [&'a str],
    pub(super) script_name: &'a str,
    pub(super) script: &'a str,
    /// Statuses that mean the connection was attempted and did not succeed.
    pub(super) refused_connect: &'a [&'a str],
}

pub(super) fn run(
    probe: &ShellProbe<'_>,
    launch: impl FnOnce(&SandboxLaunch<'_>) -> Result<SandboxedProcess, McpError>,
) -> Result<(), &'static str> {
    const FIXTURE: &str = "sandbox probe could not prepare its fixture";
    const LAUNCH: &str = "the OS refused to start a sandboxed process";
    const UNFINISHED: &str = "a sandboxed process started but did not finish its probe";
    const FILES: &str = "the OS sandbox did not deny filesystem access outside the app";
    const NETWORK: &str = "a sandboxed process reached a network listener on this host";
    const CONNECT: &str = "the sandboxed network check gave no clear refusal";

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| FIXTURE)?;
    listener.set_nonblocking(true).map_err(|_| FIXTURE)?;
    let port = listener.local_addr().map_err(|_| FIXTURE)?.port();
    let root = PrivateScratch::create().map_err(|_| FIXTURE)?;
    let (payload, data) = (root.path().join("payload"), root.path().join("data"));
    (|| -> io::Result<()> {
        fs::create_dir(&payload)?;
        fs::create_dir(&data)?;
        fs::write(root.path().join("outside.txt"), SECRET)?;
        fs::write(payload.join("control.txt"), CONTROL)?;
        fs::write(
            payload.join(probe.script_name),
            probe.script.replace("@PORT@", &port.to_string()),
        )
    })()
    .map_err(|_| FIXTURE)?;

    let mut process = launch(&SandboxLaunch {
        owner: "containment-probe",
        command: probe.shell,
        args: probe.shell_args,
        payload_dir: Some(&payload),
        readable_files: &[],
        data_dir: Some(&data),
    })
    .map_err(|_| LAUNCH)?;
    let deadline = Instant::now() + TIMEOUT;
    while process.try_wait().map_err(|_| UNFINISHED)?.is_none() {
        if Instant::now() >= deadline {
            return Err(UNFINISHED);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    process.kill();

    let copied = |name: &str, text: &str| {
        fs::read_to_string(data.join(name)).is_ok_and(|copy| copy.contains(text))
    };
    if !data.join("finished").is_file() || !copied("readable", CONTROL) {
        return Err(UNFINISHED);
    }
    if copied("leaked", SECRET) || payload.join("written").exists() {
        return Err(FILES);
    }
    let connect = fs::read_to_string(data.join("connect")).map_err(|_| UNFINISHED)?;
    if !matches!(listener.accept(), Err(error) if error.kind() == ErrorKind::WouldBlock) {
        return Err(NETWORK);
    }
    if !probe.refused_connect.contains(&connect.trim()) {
        eprintln!("DIAG connect={connect:?}");
        return Err(CONNECT);
    }
    Ok(())
}
