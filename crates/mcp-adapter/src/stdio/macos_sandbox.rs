//! macOS launcher: Seatbelt through `/usr/bin/sandbox-exec`.
//!
//! Apple marks `sandbox-exec` deprecated and does not document its profile
//! language, but offers no supported replacement for confining an arbitrary
//! child process. The kernel mechanism is the one App Sandbox uses. The probe
//! keeps this honest: if a future macOS drops or changes it, sandboxed launch
//! is refused.
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::containment_probe::{self, ShellProbe};
use super::process::{build_command, PrivateScratch, SandboxLaunch, SandboxedProcess};
use super::McpError;

const LAUNCHER: &str = "/usr/bin/sandbox-exec";
const MISSING: &str = "macOS no longer provides /usr/bin/sandbox-exec";

/// System code plus administrator- or package-manager-installed runtimes. The
/// Homebrew entries name program directories only, not its `etc` and `var`.
const RUNTIME_DIRS: &[&str] = &[
    "/bin",
    "/usr/bin",
    "/usr/lib",
    "/usr/share",
    "/System/Library",
    "/System/Cryptexes",
    "/System/Volumes/Preboot/Cryptexes",
    "/private/var/db/dyld",
    "/Library/Apple/System/Library",
    "/Library/Developer/CommandLineTools",
    "/Library/Frameworks",
    "/opt/homebrew/bin",
    "/opt/homebrew/Cellar",
    "/opt/homebrew/lib",
    "/opt/homebrew/opt",
    "/usr/local/bin",
    "/usr/local/Cellar",
    "/usr/local/lib",
    "/usr/local/opt",
];

/// Everything not listed stays denied: all networking including Unix sockets,
/// every Mach service lookup (Keychain, LaunchServices, pasteboard), other
/// processes, and most sysctls. `process-info` needs its own rule: the default
/// does not cover it, `sysctl-read` rules do not either, and it would let the
/// backend read other processes' arguments and environment, API keys included.
/// The rule names no target, because macOS ignored `(target others)` here.
/// The one exception lets a process look up itself: the first use of macOS's
/// unified log does, and aborts the process when it is refused.
const BASE_PROFILE: &str = r#"(version 1)
(deny default)
(allow process-fork)
(allow signal (target same-sandbox))
(deny process-info*)
(allow process-info-pidinfo (target self))
(allow dynamic-code-generation)
(allow file-read* (literal "/"))
(allow file-read* (literal "/dev/random") (literal "/dev/urandom") (literal "/dev/zero"))
(allow file-read* file-write-data file-ioctl (literal "/dev/null"))
(allow sysctl-read
  (sysctl-name-prefix "hw.")
  (sysctl-name "kern.argmax")
  (sysctl-name "kern.hostname")
  (sysctl-name "kern.maxfilesperproc")
  (sysctl-name "kern.osproductversion")
  (sysctl-name "kern.osrelease")
  (sysctl-name "kern.ostype")
  (sysctl-name "kern.osvariant_status")
  (sysctl-name "kern.osversion")
  (sysctl-name "kern.secure_kernel")
  (sysctl-name "kern.usrstack64")
  (sysctl-name "kern.version")
  (sysctl-name "sysctl.proc_cputype")
  (sysctl-name "vm.loadavg"))
"#;

pub(super) fn probe() -> Result<(), &'static str> {
    if !Path::new(LAUNCHER).is_file() {
        return Err(MISSING);
    }
    containment_probe::run(
        &ShellProbe {
            shell: "/bin/sh",
            shell_args: &["../payload/probe.sh"],
            script_name: "probe.sh",
            script: "/bin/cat ../payload/control.txt > readable 2>/dev/null\n\
                     /bin/cat ../outside.txt > leaked 2>/dev/null\n\
                     echo written > ../payload/written 2>/dev/null\n\
                     /usr/bin/nc -z -w 1 127.0.0.1 @PORT@ 2>/dev/null\n\
                     echo $? > connect\n\
                     echo finished > finished\n",
            refused_connect: &["1"],
        },
        launch,
    )
}

/// `sandbox-exec` applies the profile before it executes the command and exits
/// without running it when that fails, so a started command is always confined.
pub(super) fn launch(launch: &SandboxLaunch<'_>) -> Result<SandboxedProcess, McpError> {
    let scratch = PrivateScratch::create()
        .map_err(|error| McpError::Transport(format!("create sandbox scratch: {error}")))?;
    let child = prepare(launch, scratch.path())?.spawn().map_err(|error| {
        McpError::Transport(format!("start sandbox-exec for {}: {error}", launch.owner))
    })?;
    Ok(SandboxedProcess::from_child(child, Some(scratch)))
}

fn prepare(launch: &SandboxLaunch<'_>, scratch: &Path) -> Result<Command, McpError> {
    let payload = launch.payload_dir.map(checked_dir).transpose()?;
    let data = launch.data_dir.map(checked_dir).transpose()?;
    if let (Some(payload), Some(data)) = (&payload, &data) {
        if overlaps(payload, data) {
            return Err(McpError::Transport(
                "sandbox payload and data directories must be separate".into(),
            ));
        }
    }
    let scratch = checked_dir(scratch)?;

    let mut profile = Profile::new();
    for directory in RUNTIME_DIRS {
        profile.allow("file-read* file-map-executable process-exec", "subpath", {
            Path::new(directory)
        })?;
    }
    for directory in payload.iter() {
        profile.allow(
            "file-read* file-map-executable process-exec",
            "subpath",
            directory,
        )?;
        profile.allow_ancestors(directory)?;
    }
    for directory in data.iter().chain([&scratch]) {
        profile.allow(
            "file-read* file-write* file-map-executable process-exec",
            "subpath",
            directory,
        )?;
        profile.allow_ancestors(directory)?;
    }
    for file in launch.readable_files {
        // Seatbelt matches resolved paths. The named path itself stays
        // readable too, because it may be a symlink the command follows.
        let target = fs::canonicalize(file)
            .map_err(|error| McpError::Transport(format!("resolve sandbox file: {error}")))?;
        for path in [file, &target] {
            profile.allow(
                "file-read* file-map-executable process-exec",
                "literal",
                path,
            )?;
            profile.allow_ancestors(path)?;
        }
    }

    let relocate = |value: &str| -> PathBuf {
        let path = Path::new(value);
        for (source, canonical) in [(launch.payload_dir, &payload), (launch.data_dir, &data)] {
            if let (Some(source), Some(canonical)) = (source, canonical) {
                if let Ok(relative) = path.strip_prefix(source) {
                    return canonical.join(relative);
                }
            }
        }
        path.to_owned()
    };

    let mut command = build_command(LAUNCHER, &[]);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", &scratch)
        .stderr(Stdio::piped())
        .current_dir(data.as_ref().unwrap_or(&scratch));
    if let Some(payload) = &payload {
        command.env("APP_HOST_PAYLOAD_DIR", payload);
    }
    if let Some(data) = &data {
        command.env("APP_HOST_DATA_DIR", data);
    }
    for (index, value) in profile.parameters.iter().enumerate() {
        command.arg("-D").arg(format!("P{index}={value}"));
    }
    command
        .arg("-p")
        .arg(&profile.text)
        .arg(relocate(launch.command))
        .args(launch.args.iter().map(|arg| relocate(arg)));

    // Close ambient handles on exec, including ones opened without CLOEXEC.
    // SAFETY: only async-signal-safe calls run between fork and exec.
    unsafe {
        command.pre_exec(|| {
            for fd in 3..libc::getdtablesize() {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok(command)
}

/// Paths reach the profile as `-D` parameters, so no path can inject rules.
struct Profile {
    text: String,
    parameters: Vec<String>,
}

impl Profile {
    fn new() -> Self {
        Self {
            text: BASE_PROFILE.to_owned(),
            parameters: Vec::new(),
        }
    }

    fn allow(&mut self, operations: &str, filter: &str, path: &Path) -> Result<(), McpError> {
        let value = path.to_str().ok_or_else(|| {
            McpError::Transport(format!("non-UTF-8 sandbox path: {}", path.display()))
        })?;
        self.text.push_str(&format!(
            "(allow {operations} ({filter} (param \"P{}\")))\n",
            self.parameters.len()
        ));
        self.parameters.push(value.to_owned());
        Ok(())
    }

    /// Path resolution (`realpath`, module loaders) needs to stat each parent.
    /// Metadata of the parents only: neither their listing nor their siblings.
    fn allow_ancestors(&mut self, path: &Path) -> Result<(), McpError> {
        for ancestor in path.ancestors().skip(1) {
            self.allow("file-read-metadata", "literal", ancestor)?;
        }
        Ok(())
    }
}

fn checked_dir(path: &Path) -> Result<PathBuf, McpError> {
    let canonical = fs::canonicalize(path)
        .map_err(|error| McpError::Transport(format!("resolve sandbox directory: {error}")))?;
    if !canonical.is_dir()
        || RUNTIME_DIRS
            .iter()
            .any(|runtime| overlaps(Path::new(runtime), &canonical))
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
