use std::fs::{self, File};
use std::io::{self, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};

use super::process::{build_command, SandboxLaunch, SandboxedProcess};
use super::McpError;

const LAUNCHER: &str = "/usr/bin/bwrap";
const MISSING: &str = "install the distribution's Bubblewrap package (/usr/bin/bwrap)";
const UNAVAILABLE: &str =
    "Bubblewrap could not establish the required Linux namespaces and syscall filter";
const APPARMOR_USERNS: &str = "Bubblewrap could not establish the required Linux namespaces; AppArmor restricts unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns=1) and needs a profile that allows userns for /usr/bin/bwrap";
const APPARMOR_USERNS_SYSCTL: &str = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";
const PAYLOAD: &str = "/kestral-payload";
const DATA: &str = "/kestral-data";
const RUNTIME_DIRS: &[&str] = &[
    "/usr/bin",
    "/usr/lib",
    "/usr/lib64",
    "/bin",
    "/lib",
    "/lib64",
];

fn launcher() -> Result<Command, &'static str> {
    if !Path::new(LAUNCHER).is_file() {
        return Err(MISSING);
    }
    let filter = socket_filter().map_err(|_| UNAVAILABLE)?;
    let mut cmd = build_command(LAUNCHER, &[]);
    cmd.env_clear()
        .current_dir("/")
        .stderr(Stdio::piped())
        .args([
            "--unshare-user",
            "--disable-userns",
            "--unshare-ipc",
            "--unshare-pid",
            "--unshare-net",
            "--unshare-uts",
            "--cap-drop",
            "ALL",
            "--die-with-parent",
            "--new-session",
            "--proc",
            "/proc",
            "--remount-ro",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--clearenv",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--seccomp",
        ])
        .arg(filter.as_raw_fd().to_string());

    for dir in RUNTIME_DIRS {
        cmd.args(["--ro-bind-try", dir, dir]);
    }

    // Close ambient handles on exec, including ones opened by dependencies
    // without CLOEXEC. Retain only the standard streams and the filter fd,
    // which Bubblewrap reads and closes before starting the backend.
    // SAFETY: the child closure owns the fd and uses only raw syscalls/errno.
    unsafe {
        cmd.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) < 0
                || libc::fcntl(filter.as_raw_fd(), libc::F_SETFD, 0) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(cmd)
}

pub(super) fn probe() -> Result<(), &'static str> {
    probe_launch().map_err(|reason| {
        let restricted =
            fs::read_to_string(APPARMOR_USERNS_SYSCTL).is_ok_and(|value| value.trim() == "1");
        if reason == UNAVAILABLE && restricted {
            APPARMOR_USERNS
        } else {
            reason
        }
    })
}

fn probe_launch() -> Result<(), &'static str> {
    let mut cmd = launcher()?;
    let mut child = cmd
        .args(["--remount-ro", "/", "--", "/usr/bin/true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success().then_some(()).ok_or(UNAVAILABLE),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(UNAVAILABLE);
            }
        }
    }
}

pub(super) fn launch(launch: &SandboxLaunch<'_>) -> Result<SandboxedProcess, McpError> {
    let child = spawn_from_launcher_thread(prepare(launch)?).map_err(|error| {
        McpError::Transport(format!("start Bubblewrap for {}: {error}", launch.owner))
    })?;
    Ok(SandboxedProcess::from_child(child, None))
}

/// `--die-with-parent` uses the parent-death signal, which Linux ties to the
/// *thread* that forked, not to the process. Hosts launch from pooled blocking
/// workers that exit when idle, which would kill a healthy backend. One thread
/// that lives as long as the host therefore forks every sandbox.
fn spawn_from_launcher_thread(command: Command) -> io::Result<Child> {
    type Job = (Command, mpsc::Sender<io::Result<Child>>);
    static LAUNCHER_THREAD: OnceLock<mpsc::Sender<Job>> = OnceLock::new();

    let stopped = || io::Error::other("sandbox launcher thread stopped");
    let jobs = LAUNCHER_THREAD.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for (mut command, reply) in jobs {
                if let Err(mpsc::SendError(Ok(mut orphan))) = reply.send(command.spawn()) {
                    let _ = orphan.kill();
                    let _ = orphan.wait();
                }
            }
        });
        sender
    });
    let (reply, result) = mpsc::channel();
    jobs.send((command, reply)).map_err(|_| stopped())?;
    result.recv().map_err(|_| stopped())?
}

fn prepare(launch: &SandboxLaunch<'_>) -> Result<Command, McpError> {
    let payload = launch.payload_dir.map(checked_dir).transpose()?;
    let data = launch.data_dir.map(checked_dir).transpose()?;
    if let (Some(payload), Some(data)) = (&payload, &data) {
        if overlaps(payload, data) {
            return Err(McpError::Transport(
                "sandbox payload and data directories must be separate".into(),
            ));
        }
    }

    let relocate = |value: &str| -> PathBuf {
        let path = Path::new(value);
        for (source, canonical, mount) in [
            (launch.payload_dir, &payload, PAYLOAD),
            (launch.data_dir, &data, DATA),
        ] {
            let (Some(source), Some(canonical)) = (source, canonical) else {
                continue;
            };
            if let Ok(relative) = path
                .strip_prefix(source)
                .or_else(|_| path.strip_prefix(canonical))
            {
                return Path::new(mount).join(relative);
            }
        }
        path.to_owned()
    };

    let mut cmd = launcher().map_err(|reason| McpError::Transport(reason.into()))?;
    for file in launch.readable_files {
        let source = fs::canonicalize(file)
            .map_err(|error| McpError::Transport(format!("resolve sandbox file: {error}")))?;
        cmd.arg("--ro-bind").arg(source).arg(file);
    }
    // An interpreter outside the system directories is readable on its own.
    let command = relocate(launch.command);
    let elsewhere = command.is_absolute()
        && command == Path::new(launch.command)
        && !RUNTIME_DIRS.iter().any(|dir| command.starts_with(dir));
    if elsewhere && !launch.readable_files.contains(&command) {
        let source = fs::canonicalize(&command)
            .map_err(|error| McpError::Transport(format!("resolve sandbox command: {error}")))?;
        cmd.arg("--ro-bind").arg(source).arg(&command);
    }
    if let Some(payload) = &payload {
        cmd.arg("--ro-bind").arg(payload).arg(PAYLOAD).args([
            "--setenv",
            "APP_HOST_PAYLOAD_DIR",
            PAYLOAD,
        ]);
    }
    if let Some(data) = &data {
        cmd.arg("--bind")
            .arg(data)
            .arg(DATA)
            .args(["--setenv", "APP_HOST_DATA_DIR", DATA]);
    }
    cmd.args([
        "--chdir",
        if data.is_some() { DATA } else { "/tmp" },
        "--remount-ro",
        "/",
        "--",
    ])
    .arg(command)
    .args(launch.args.iter().map(|arg| relocate(arg)));
    Ok(cmd)
}

fn checked_dir(path: &Path) -> Result<PathBuf, McpError> {
    let canonical = fs::canonicalize(path)
        .map_err(|e| McpError::Transport(format!("resolve sandbox directory: {e}")))?;
    if !canonical.is_dir()
        || RUNTIME_DIRS
            .iter()
            .map(fs::canonicalize)
            .filter_map(Result::ok)
            .any(|runtime| overlaps(&runtime, &canonical))
    {
        return Err(McpError::Transport(
            "sandbox directories must not overlap system runtime directories".into(),
        ));
    }
    Ok(canonical)
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

/// Syscalls denied with `EPERM`. Socket creation (including non-IP sockets)
/// and io_uring, whose operations do not traverse this syscall filter, plus
/// the kernel keyring API: user namespaces do not separate the inherited
/// session keyring, so it would otherwise expose the user's stored keys.
const DENIED_SYSCALLS: &[libc::c_long] = &[
    libc::SYS_socket,
    libc::SYS_io_uring_setup,
    libc::SYS_add_key,
    libc::SYS_keyctl,
    libc::SYS_request_key,
];

/// Native-ABI classic BPF over `struct seccomp_data` (syscall at byte 0,
/// audit architecture at byte 4).
fn socket_filter() -> io::Result<File> {
    const LOAD_WORD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const JUMP_EQ: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const JUMP_GE: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
    const RET: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
    #[cfg(target_arch = "x86_64")]
    const ARCH: u32 = 0xc000_003e; // AUDIT_ARCH_X86_64
    #[cfg(target_arch = "aarch64")]
    const ARCH: u32 = 0xc000_00b7; // AUDIT_ARCH_AARCH64

    // Each jump's true branch skips to the trailing deny instruction.
    let denied = DENIED_SYSCALLS.len() as u8;
    let mut instructions = vec![
        (LOAD_WORD, 0, 0, 4),
        (JUMP_EQ, 1, 0, ARCH),
        (RET, 0, 0, libc::SECCOMP_RET_KILL_PROCESS),
        (LOAD_WORD, 0, 0, 0),
        (JUMP_GE, denied + 1, 0, 0x4000_0000), // also reject x32 syscall encoding
    ];
    for (index, syscall) in (0u8..).zip(DENIED_SYSCALLS) {
        instructions.push((JUMP_EQ, denied - index, 0, *syscall as u32));
    }
    instructions.push((RET, 0, 0, libc::SECCOMP_RET_ALLOW));
    instructions.push((RET, 0, 0, libc::SECCOMP_RET_ERRNO | libc::EPERM as u32));
    // SAFETY: C string is NUL-terminated; a successful fd is owned here.
    let fd = unsafe { libc::memfd_create(c"kestral-stdio-filter".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    for (code, jt, jf, operand) in instructions {
        file.write_all(&code.to_ne_bytes())?;
        file.write_all(&[jt, jf])?;
        file.write_all(&operand.to_ne_bytes())?;
    }
    file.rewind()?;
    Ok(file)
}
