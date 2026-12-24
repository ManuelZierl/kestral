//! Windows launcher: an AppContainer without capabilities in a Job Object.
//!
//! An AppContainer process may open only objects whose ACL names its package
//! SID (or all app packages, as Windows and Program Files do), and Windows
//! blocks its network, loopback included, unless it holds a capability. The
//! package SID here is derived from the exact authority set, so access granted
//! for one app, payload, or data revision is useless to any other.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_void, OsStr};
use std::io::{self, Write as _};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{
    LocalFree, SetHandleInformation, ERROR_ACCESS_DENIED, HANDLE, HANDLE_FLAG_INHERIT,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Authorization::{
    BuildTrusteeWithSidW, ConvertSidToStringSidW, GetExplicitEntriesFromAclW,
    GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W,
    GRANT_ACCESS, REVOKE_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, GetAppContainerFolderPath,
};
use windows_sys::Win32::Security::{
    EqualSid, FreeSid, GetTokenInformation, TokenAppContainerSid, TokenIsAppContainer, ACL,
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR,
    PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, TOKEN_APPCONTAINER_INFORMATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, OpenProcessToken, ResumeThread, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use super::containment_probe::{self, ShellProbe};
use super::process::{BackendProcess, SandboxLaunch, SandboxedProcess};
use super::McpError;

/// How long one successful enforcement check stands in for the next.
const VERIFIED_FOR: Duration = Duration::from_secs(300);
const TERMINATION_TIMEOUT_MS: u32 = 5_000;
const READ_AND_EXECUTE: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
const READ_WRITE_AND_EXECUTE: u32 = READ_AND_EXECUTE | FILE_GENERIC_WRITE | DELETE;

/// Starting an AppContainer process does not show that this host filters its
/// network: that is the job of Windows services which can be turned off. The
/// check therefore runs a real contained process and remembers only success.
pub(super) fn probe() -> Result<(), &'static str> {
    static VERIFIED_AT: Mutex<Option<Instant>> = Mutex::new(None);

    let mut verified_at = lock(&VERIFIED_AT);
    if verified_at.is_some_and(|at| at.elapsed() < VERIFIED_FOR) {
        return Ok(());
    }
    *verified_at = None;
    let shell = system_root().join("System32").join("cmd.exe");
    containment_probe::run(
        &ShellProbe {
            shell: shell.to_str().ok_or("the Windows directory is not UTF-8")?,
            shell_args: &["/d", "/c", "..\\payload\\probe.cmd"],
            script_name: "probe.cmd",
            // Diagnostics go to a file: an AppContainer may be unable to open
            // `nul`, and cmd skips a command whose redirection fails.
            script: "@echo off\r\n\
                     type ..\\payload\\control.txt >readable 2>log\r\n\
                     type ..\\outside.txt >leaked 2>log\r\n\
                     echo written >..\\payload\\written 2>log\r\n\
                     \"%SystemRoot%\\System32\\curl.exe\" --silent --noproxy * --max-time 1 http://127.0.0.1:@PORT@/ >log 2>&1\r\n\
                     >connect echo %ERRORLEVEL%\r\n\
                     >finished echo finished\r\n",
            // curl: could not connect, or timed out.
            refused_connect: &["7", "28"],
        },
        launch_contained,
    )?;
    *verified_at = Some(Instant::now());
    Ok(())
}

pub(super) fn launch(launch: &SandboxLaunch<'_>) -> Result<SandboxedProcess, McpError> {
    probe().map_err(|reason| McpError::Transport(reason.into()))?;
    launch_contained(launch)
}

fn launch_contained(launch: &SandboxLaunch<'_>) -> Result<SandboxedProcess, McpError> {
    if let (Some(payload), Some(data)) = (launch.payload_dir, launch.data_dir) {
        let (payload, data) = (canonical(payload)?, canonical(data)?);
        if payload.starts_with(&data) || data.starts_with(&payload) {
            return Err(McpError::Transport(
                "sandbox payload and data directories must be separate".into(),
            ));
        }
    }
    let container = AppContainer::acquire(launch)?;
    let folder = container.folder()?;
    let scratch = folder.join("Temp");
    std::fs::create_dir_all(&scratch).map_err(|error| fail("create sandbox scratch", error))?;
    // Windows itself appends `Packages\<name>\AC` to LOCALAPPDATA for the new
    // process and points TEMP and TMP below it, so it needs the common parent.
    let local_app_data = folder
        .ancestors()
        .nth(3)
        .ok_or_else(|| McpError::Transport("unexpected AppContainer folder".into()))?;
    let environment = environment_block(launch, local_app_data, &scratch);

    let (child_stdin, stdin) = pipe(PipeEnd::Read)?;
    let (child_stdout, stdout) = pipe(PipeEnd::Write)?;
    let (child_stderr, stderr) = pipe(PipeEnd::Write)?;
    let handles = [
        child_stdin.as_raw_handle() as HANDLE,
        child_stdout.as_raw_handle() as HANDLE,
        child_stderr.as_raw_handle() as HANDLE,
    ];
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: container.sid.0,
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let mut attributes = AttributeList::new(2)?;
    // SAFETY: `handles` and `capabilities` outlive CreateProcessW below.
    unsafe {
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, &handles)?;
        attributes.set(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            &capabilities,
        )?;
    }

    let job = kill_on_close_job()?;
    let application = wide(launch.command);
    let mut command_line = wide(command_line(launch.command, launch.args));
    let directory = wide(launch.data_dir.unwrap_or(&scratch));
    // SAFETY: all pointers reference live, NUL-terminated or sized buffers.
    let (process, thread) = unsafe {
        let mut startup: STARTUPINFOEXW = zeroed();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        startup.lpAttributeList = attributes.as_raw();
        let mut created: PROCESS_INFORMATION = zeroed();
        if CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut created,
        ) == 0
        {
            return Err(last_error("create AppContainer process"));
        }
        (
            OwnedHandle::from_raw_handle(created.hProcess as _),
            OwnedHandle::from_raw_handle(created.hThread as _),
        )
    };
    let process = AppContainerProcess {
        process,
        job,
        _container: container,
    };
    // The process is still suspended: no backend code has run yet, and any
    // failure below drops `process`, which terminates it.
    process.contain()?;
    if unsafe { ResumeThread(thread.as_raw_handle() as HANDLE) } == u32::MAX {
        return Err(last_error("resume AppContainer process"));
    }

    Ok(SandboxedProcess {
        stdin: Some(Box::new(std::fs::File::from(stdin))),
        stdout: Some(Box::new(std::fs::File::from(stdout))),
        stderr: Some(Box::new(std::fs::File::from(stderr))),
        process: BackendProcess::AppContainer(process),
    })
}

/// A contained process tree. Dropping it terminates the tree first and then
/// releases the container.
pub(super) struct AppContainerProcess {
    process: OwnedHandle,
    job: OwnedHandle,
    _container: AppContainer,
}

impl AppContainerProcess {
    fn raw(&self) -> HANDLE {
        self.process.as_raw_handle() as HANDLE
    }

    /// Put the suspended process in its job and check the token it really got.
    fn contain(&self) -> Result<(), McpError> {
        // SAFETY: handles are owned by `self`; buffers match the queried class.
        unsafe {
            if AssignProcessToJobObject(self.job.as_raw_handle() as HANDLE, self.raw()) == 0 {
                return Err(last_error("contain backend in Job Object"));
            }
            let mut token = null_mut();
            if OpenProcessToken(self.raw(), TOKEN_QUERY, &mut token) == 0 {
                return Err(last_error("open backend token"));
            }
            let token = OwnedHandle::from_raw_handle(token as _);
            let token = token.as_raw_handle() as HANDLE;
            let mut contained = 0u32;
            let mut length = 0u32;
            if GetTokenInformation(
                token,
                TokenIsAppContainer,
                (&mut contained as *mut u32).cast(),
                size_of::<u32>() as u32,
                &mut length,
            ) == 0
            {
                return Err(last_error("inspect backend token"));
            }
            // A SID is at most 68 bytes; u64 elements keep the header aligned.
            let mut buffer = [0u64; 32];
            if GetTokenInformation(
                token,
                TokenAppContainerSid,
                buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&buffer) as u32,
                &mut length,
            ) == 0
            {
                return Err(last_error("inspect backend package SID"));
            }
            let information = &*buffer.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>();
            if contained == 0
                || information.TokenAppContainer.is_null()
                || EqualSid(information.TokenAppContainer, self._container.sid.0) == 0
            {
                return Err(McpError::Transport(
                    "Windows did not place the backend in its AppContainer".into(),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        // SAFETY: the process handle is owned by `self`.
        unsafe {
            if WaitForSingleObject(self.raw(), 0) != WAIT_OBJECT_0 {
                return Ok(None);
            }
            let mut code = 0;
            if GetExitCodeProcess(self.raw(), &mut code) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Some(ExitStatus::from_raw(code)))
        }
    }
}

impl Drop for AppContainerProcess {
    fn drop(&mut self) {
        // SAFETY: both handles are owned by `self`. TerminateProcess covers a
        // process that never reached its job.
        unsafe {
            TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1);
            TerminateProcess(self.raw(), 1);
            WaitForSingleObject(self.raw(), TERMINATION_TIMEOUT_MS);
        }
    }
}

struct Sid(PSID);

// SAFETY: the SID is an immutable heap allocation owned by this value.
unsafe impl Send for Sid {}
unsafe impl Sync for Sid {}

impl Drop for Sid {
    fn drop(&mut self) {
        unsafe { FreeSid(self.0) };
    }
}

/// Containers used by running processes, and directory trees this host has
/// already opened to them. One lock also serializes ACL read-modify-write.
#[derive(Default)]
struct Containers {
    users: BTreeMap<String, usize>,
    prepared: BTreeSet<String>,
}

static CONTAINERS: Mutex<Containers> = Mutex::new(Containers {
    users: BTreeMap::new(),
    prepared: BTreeSet::new(),
});

struct AppContainer {
    name: String,
    sid: Sid,
    /// Single host files whose access is withdrawn with the last user. The
    /// host-owned payload and data trees keep their entry: only this exact
    /// authority set can ever present the SID it names.
    files: Vec<PathBuf>,
}

impl AppContainer {
    fn acquire(launch: &SandboxLaunch<'_>) -> Result<Self, McpError> {
        let mut containers = lock(&CONTAINERS);
        let name = container_name(launch);
        let first_user = !containers.users.contains_key(&name);
        if first_user {
            // Also clears scratch space left behind by a crashed host.
            unsafe { DeleteAppContainerProfile(wide(&name).as_ptr()) };
        }
        let sid = open_profile(&name)?;
        // From here on, dropping `container` undoes a partial grant.
        *containers.users.entry(name.clone()).or_default() += 1;
        let container = Self {
            name,
            sid,
            files: launch.readable_files.to_vec(),
        };
        if first_user {
            let granted = container.grant(launch, &mut containers.prepared);
            if let Err(error) = granted {
                drop(containers);
                return Err(error);
            }
        }
        Ok(container)
    }

    fn grant(
        &self,
        launch: &SandboxLaunch<'_>,
        prepared: &mut BTreeSet<String>,
    ) -> Result<(), McpError> {
        for file in &self.files {
            match edit_acl(file, &self.sid, Some((READ_AND_EXECUTE, 0))) {
                // Not ours to change. Files under Program Files are already
                // readable to every AppContainer; otherwise the launch fails.
                Err(ERROR_ACCESS_DENIED) => {}
                result => result.map_err(|code| acl_error(file, code))?,
            }
        }
        let trees = [
            (launch.payload_dir, READ_AND_EXECUTE),
            (launch.data_dir, READ_WRITE_AND_EXECUTE),
        ];
        let intact = trees
            .iter()
            .filter_map(|(root, _)| *root)
            .all(|root| has_entry(root, &self.sid).unwrap_or(false));
        if intact && prepared.contains(&self.name) {
            return Ok(());
        }
        prepared.remove(&self.name);
        for (root, access) in trees {
            let Some(root) = root else { continue };
            // Windows propagates the entry through the tree. A link planted by
            // an earlier run must not carry it to files outside.
            refuse_links(root)?;
            edit_acl(
                root,
                &self.sid,
                Some((access, OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE)),
            )
            .map_err(|code| acl_error(root, code))?;
        }
        prepared.insert(self.name.clone());
        Ok(())
    }

    /// The container's private folder; its `Temp` is the scratch space.
    fn folder(&self) -> Result<PathBuf, McpError> {
        // SAFETY: both returned strings are freed after being copied.
        unsafe {
            let mut sid = null_mut();
            if ConvertSidToStringSidW(self.sid.0, &mut sid) == 0 {
                return Err(last_error("format AppContainer SID"));
            }
            let mut folder = null_mut();
            let status = GetAppContainerFolderPath(sid, &mut folder);
            LocalFree(sid.cast());
            if status != 0 {
                return Err(McpError::Transport(format!(
                    "locate AppContainer folder failed: {status:#x}"
                )));
            }
            let length = (0..).take_while(|&index| *folder.add(index) != 0).count();
            let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(folder, length));
            CoTaskMemFree(folder.cast());
            Ok(PathBuf::from(path))
        }
    }
}

impl Drop for AppContainer {
    fn drop(&mut self) {
        let mut containers = lock(&CONTAINERS);
        let remaining = containers.users.get_mut(&self.name).map_or(0, |users| {
            *users -= 1;
            *users
        });
        if remaining > 0 {
            return;
        }
        containers.users.remove(&self.name);
        for file in &self.files {
            let _ = edit_acl(file, &self.sid, None);
        }
        unsafe { DeleteAppContainerProfile(wide(&self.name).as_ptr()) };
    }
}

fn open_profile(name: &str) -> Result<Sid, McpError> {
    let name = wide(name);
    let mut sid = null_mut();
    // SAFETY: `name` is NUL-terminated; the returned SID is owned by `Sid`.
    let mut status = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            name.as_ptr(),
            name.as_ptr(),
            null(),
            0,
            &mut sid,
        )
    };
    const ALREADY_EXISTS: i32 = 0x8007_00b7_u32 as i32;
    if status == ALREADY_EXISTS {
        status = unsafe {
            windows_sys::Win32::Security::Isolation::DeriveAppContainerSidFromAppContainerName(
                name.as_ptr(),
                &mut sid,
            )
        };
    }
    if status != 0 {
        return Err(McpError::Transport(format!(
            "create AppContainer profile failed: {status:#x}"
        )));
    }
    Ok(Sid(sid))
}

fn container_name(launch: &SandboxLaunch<'_>) -> String {
    let mut identity = Sha256::new();
    let mut part = |role: &str, value: &OsStr| {
        let value = value.as_encoded_bytes();
        let _ = write!(identity, "{role}:{}:", value.len());
        identity.update(value);
    };
    part("owner", OsStr::new(launch.owner));
    for (role, directory) in [("payload", launch.payload_dir), ("data", launch.data_dir)] {
        if let Some(directory) = directory {
            part(role, directory.as_os_str());
        }
    }
    for file in launch.readable_files {
        part("file", file.as_os_str());
    }
    let digest = format!("{:x}", identity.finalize());
    // Profile names are limited to 64 characters.
    format!("Kestral.{}", &digest[..40])
}

/// Replace this container's explicit entry in `path`'s DACL, or remove it.
fn edit_acl(path: &Path, sid: &Sid, grant: Option<(u32, u32)>) -> Result<(), u32> {
    let path = wide(path);
    with_dacl(&path, |dacl| unsafe {
        let mut entry: EXPLICIT_ACCESS_W = zeroed();
        BuildTrusteeWithSidW(&mut entry.Trustee, sid.0);
        match grant {
            Some((access, inheritance)) => {
                entry.grfAccessPermissions = access;
                entry.grfAccessMode = GRANT_ACCESS;
                entry.grfInheritance = inheritance;
            }
            None => entry.grfAccessMode = REVOKE_ACCESS,
        }
        let mut updated: *mut ACL = null_mut();
        let status = SetEntriesInAclW(1, &entry, dacl, &mut updated);
        if status != 0 {
            return Err(status);
        }
        let status = SetNamedSecurityInfoW(
            path.as_ptr().cast_mut(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            updated,
            null(),
        );
        LocalFree(updated.cast());
        if status == 0 {
            Ok(())
        } else {
            Err(status)
        }
    })
}

fn has_entry(path: &Path, sid: &Sid) -> Result<bool, u32> {
    with_dacl(&wide(path), |dacl| unsafe {
        let mut count = 0;
        let mut entries: *mut EXPLICIT_ACCESS_W = null_mut();
        let status = GetExplicitEntriesFromAclW(dacl, &mut count, &mut entries);
        if status != 0 {
            return Err(status);
        }
        let found = count > 0
            && std::slice::from_raw_parts(entries, count as usize)
                .iter()
                .any(|entry| {
                    entry.Trustee.TrusteeForm == TRUSTEE_IS_SID
                        && EqualSid(entry.Trustee.ptstrName as PSID, sid.0) != 0
                });
        LocalFree(entries.cast());
        Ok(found)
    })
}

/// Volumes without ACLs (FAT, exFAT) yield a null DACL, which AppContainer
/// checks do not restrict, so they cannot hold sandboxed files.
fn with_dacl<T>(
    path: &[u16],
    use_dacl: impl FnOnce(*const ACL) -> Result<T, u32>,
) -> Result<T, u32> {
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: the DACL points into `descriptor`, freed after its last use.
    unsafe {
        let status = GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        );
        if status != 0 {
            return Err(status);
        }
        let result = if dacl.is_null() {
            Err(windows_sys::Win32::Foundation::ERROR_NO_SECURITY_ON_OBJECT)
        } else {
            use_dacl(dacl)
        };
        LocalFree(descriptor);
        result
    }
}

fn refuse_links(root: &Path) -> Result<(), McpError> {
    let metadata =
        std::fs::symlink_metadata(root).map_err(|error| fail("inspect sandbox path", error))?;
    // Covers symbolic links and junctions.
    if metadata.file_type().is_symlink() {
        return Err(McpError::Transport(format!(
            "sandboxed directories must not contain links: {}",
            root.display()
        )));
    }
    if metadata.is_dir() {
        for entry in
            std::fs::read_dir(root).map_err(|error| fail("read sandbox directory", error))?
        {
            refuse_links(
                &entry
                    .map_err(|error| fail("read sandbox directory", error))?
                    .path(),
            )?;
        }
    }
    Ok(())
}

struct AttributeList {
    buffer: Vec<u64>,
}

impl AttributeList {
    fn new(count: u32) -> Result<Self, McpError> {
        let mut size = 0;
        // SAFETY: the first call only reports the required size.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size);
            let mut buffer = vec![0u64; size.div_ceil(size_of::<u64>())];
            if InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), count, 0, &mut size)
                == 0
            {
                return Err(last_error("initialize process attributes"));
            }
            Ok(Self { buffer })
        }
    }

    fn as_raw(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr().cast()
    }

    /// # Safety
    /// `value` must stay alive until the attribute list has been used.
    unsafe fn set<T>(&mut self, attribute: usize, value: &T) -> Result<(), McpError> {
        if UpdateProcThreadAttribute(
            self.as_raw(),
            0,
            attribute,
            (value as *const T).cast::<c_void>(),
            size_of::<T>(),
            null_mut(),
            null(),
        ) == 0
        {
            return Err(last_error("set process attribute"));
        }
        Ok(())
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.as_raw()) };
    }
}

/// Tie an ordinary child and its later descendants to one job, so ending the
/// job ends them all. Descendants started before the assignment are missed.
pub(super) fn job_for(child: &std::process::Child) -> Result<OwnedHandle, McpError> {
    let job = kill_on_close_job()?;
    // SAFETY: both handles are live for the duration of the call.
    if unsafe {
        AssignProcessToJobObject(
            job.as_raw_handle() as HANDLE,
            child.as_raw_handle() as HANDLE,
        )
    } == 0
    {
        return Err(last_error("contain backend in Job Object"));
    }
    Ok(job)
}

fn kill_on_close_job() -> Result<OwnedHandle, McpError> {
    // SAFETY: a non-null job handle is owned here; `limits` matches its class.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(last_error("create backend Job Object"));
        }
        let job = OwnedHandle::from_raw_handle(job as _);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            return Err(last_error("limit backend Job Object"));
        }
        Ok(job)
    }
}

enum PipeEnd {
    Read,
    Write,
}

/// Returns `(child end, host end)`. Only the child end is inheritable.
fn pipe(child: PipeEnd) -> Result<(OwnedHandle, OwnedHandle), McpError> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: both handles are owned immediately after a successful call.
    unsafe {
        if CreatePipe(&mut read, &mut write, &attributes, 0) == 0 {
            return Err(last_error("create pipe"));
        }
        let read = OwnedHandle::from_raw_handle(read as _);
        let write = OwnedHandle::from_raw_handle(write as _);
        let (child, host) = match child {
            PipeEnd::Read => (read, write),
            PipeEnd::Write => (write, read),
        };
        if SetHandleInformation(host.as_raw_handle() as HANDLE, HANDLE_FLAG_INHERIT, 0) == 0 {
            return Err(last_error("restrict pipe inheritance"));
        }
        Ok((child, host))
    }
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from)
}

fn environment_block(
    launch: &SandboxLaunch<'_>,
    local_app_data: &Path,
    scratch: &Path,
) -> Vec<u16> {
    let root = system_root();
    let mut path = root.join("System32").into_os_string();
    path.push(";");
    path.push(&root);
    let one = || OsStr::new("1").to_owned();
    // Sorted by name, as Windows expects.
    let mut variables = vec![
        ("LOCALAPPDATA", local_app_data.as_os_str().to_owned()),
        // Node otherwise resolves entry points through parent directories
        // that an AppContainer may not inspect.
        ("NODE_PRESERVE_SYMLINKS", one()),
        ("NODE_PRESERVE_SYMLINKS_MAIN", one()),
        ("PATH", path),
        (
            "SystemDrive",
            std::env::var_os("SystemDrive").unwrap_or_else(|| "C:".into()),
        ),
        ("SystemRoot", root.clone().into_os_string()),
        ("TEMP", scratch.as_os_str().to_owned()),
        ("TMP", scratch.as_os_str().to_owned()),
        ("WINDIR", root.into_os_string()),
    ];
    if let Some(payload) = launch.payload_dir {
        variables.insert(0, ("APP_HOST_PAYLOAD_DIR", payload.as_os_str().to_owned()));
    }
    if let Some(data) = launch.data_dir {
        variables.insert(0, ("APP_HOST_DATA_DIR", data.as_os_str().to_owned()));
    }
    let mut block = Vec::new();
    for (name, value) in variables {
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block
}

fn command_line(command: &str, args: &[&str]) -> String {
    std::iter::once(command)
        .chain(args.iter().copied())
        .map(quote_argument)
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_argument(argument: &str) -> String {
    if !argument.is_empty() && !argument.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return argument.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for ch in argument.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        quoted.push(ch);
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes));
    quoted.push('"');
    quoted
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

fn canonical(path: &Path) -> Result<PathBuf, McpError> {
    std::fs::canonicalize(path).map_err(|error| fail("resolve sandbox directory", error))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn acl_error(path: &Path, code: u32) -> McpError {
    fail(
        &format!("grant sandbox access to '{}'", path.display()),
        io::Error::from_raw_os_error(code as i32),
    )
}

fn fail(action: &str, error: io::Error) -> McpError {
    McpError::Transport(format!("{action} failed: {error}"))
}

fn last_error(action: &str) -> McpError {
    fail(action, io::Error::last_os_error())
}
