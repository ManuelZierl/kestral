//! Native process launch and teardown. No JSON-RPC or protocol state.
use super::ProcessTreeCleanupSupport;
#[cfg(windows)]
use crate::errors::McpError;
#[cfg(windows)]
use std::ffi::OsStr;
#[cfg(windows)]
use std::path::Path;
use std::process::{Child, Command, Stdio};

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

pub(super) enum BackendProcess {
    Child(Child),
    #[cfg(windows)]
    Windows(WindowsBackendProcess),
}

impl BackendProcess {
    pub(super) fn shutdown(&mut self) {
        match self {
            Self::Child(child) => {
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                #[cfg(windows)]
                let _ = child.kill();
                #[cfg(not(any(unix, windows)))]
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(windows)]
            Self::Windows(process) => process.shutdown(),
        }
    }
}

#[cfg(windows)]
pub(super) struct WindowsBackendProcess {
    process: WindowsHandle,
    job: WindowsHandle,
    thread: WindowsHandle,
    guards: WindowsSandboxGuards,
}

#[cfg(windows)]
unsafe impl Send for WindowsBackendProcess {}

#[cfg(windows)]
unsafe impl Sync for WindowsBackendProcess {}

#[cfg(windows)]
impl WindowsBackendProcess {
    fn shutdown(&mut self) {
        unsafe {
            let wait = windows_sys::Win32::System::Threading::WaitForSingleObject(
                self.process.as_raw(),
                250,
            );
            if wait == windows_sys::Win32::Foundation::WAIT_TIMEOUT {
                let _ = windows_sys::Win32::System::JobObjects::TerminateJobObject(
                    self.job.as_raw(),
                    1,
                );
                let _ = windows_sys::Win32::System::Threading::WaitForSingleObject(
                    self.process.as_raw(),
                    windows_sys::Win32::System::Threading::INFINITE,
                );
            }
        }
        self.thread.close();
        self.process.close();
        self.job.close();
        self.guards.acl_guards.clear();
        let _ = self.guards.app_container_sid.take();
    }
}

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;

#[cfg(windows)]
pub(super) struct WindowsHandle {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
unsafe impl Send for WindowsHandle {}

#[cfg(windows)]
unsafe impl Sync for WindowsHandle {}

#[cfg(windows)]
impl WindowsHandle {
    fn new(handle: windows_sys::Win32::Foundation::HANDLE) -> Self {
        Self { handle }
    }

    fn as_raw(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.handle
    }

    pub(super) fn into_file(mut self) -> std::fs::File {
        use std::os::windows::io::FromRawHandle;
        let handle = self.handle;
        self.handle = std::ptr::null_mut();
        unsafe { std::fs::File::from_raw_handle(handle as _) }
    }

    fn close(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                let _ = windows_sys::Win32::Foundation::CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(windows)]
impl Drop for WindowsHandle {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(windows)]
struct WindowsAppContainerSid {
    sid: windows_sys::Win32::Security::PSID,
    name: Vec<u16>,
    delete_profile_on_drop: bool,
}

#[cfg(windows)]
impl WindowsAppContainerSid {
    fn as_raw(&self) -> windows_sys::Win32::Security::PSID {
        self.sid
    }

    fn preserve_profile(&mut self) {
        self.delete_profile_on_drop = false;
    }
}

#[cfg(windows)]
impl Drop for WindowsAppContainerSid {
    fn drop(&mut self) {
        unsafe {
            if self.delete_profile_on_drop {
                let _ = windows_sys::Win32::Security::Isolation::DeleteAppContainerProfile(
                    self.name.as_ptr(),
                );
            }
            if !self.sid.is_null() {
                let _ = windows_sys::Win32::Security::FreeSid(self.sid);
            }
        }
    }
}

#[cfg(windows)]
struct WindowsDirectoryAclGuard {
    path: Vec<u16>,
    original_dacl: *mut windows_sys::Win32::Security::ACL,
    security_descriptor: windows_sys::Win32::Security::PSECURITY_DESCRIPTOR,
}

#[cfg(windows)]
unsafe impl Send for WindowsDirectoryAclGuard {}

#[cfg(windows)]
unsafe impl Sync for WindowsDirectoryAclGuard {}

#[cfg(windows)]
impl Drop for WindowsDirectoryAclGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = set_file_dacl(self.path.as_ptr(), self.original_dacl);
            let _ = windows_sys::Win32::Foundation::LocalFree(self.security_descriptor as _);
        }
    }
}

#[cfg(windows)]
struct WindowsSandboxGuards {
    app_container_sid: Option<WindowsAppContainerSid>,
    acl_guards: Vec<WindowsDirectoryAclGuard>,
}

#[cfg(windows)]
pub(super) struct WindowsSandboxedLaunch<'a> {
    app_container_name: &'a str,
    command: &'a str,
    args: &'a [&'a str],
    payload_dir: &'a Path,
    data_dir: &'a Path,
    environment: &'a [(&'a str, &'a str)],
}

#[cfg(windows)]
impl<'a> WindowsSandboxedLaunch<'a> {
    pub(super) fn new(
        app_container_name: &'a str,
        command: &'a str,
        args: &'a [&'a str],
        payload_dir: &'a Path,
        data_dir: &'a Path,
        environment: &'a [(&'a str, &'a str)],
    ) -> Result<Self, McpError> {
        Ok(Self {
            app_container_name,
            command,
            args,
            payload_dir,
            data_dir,
            environment,
        })
    }

    pub(super) fn spawn(self) -> Result<WindowsSandboxedProcess, McpError> {
        use std::mem::{size_of, zeroed};
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::Security::Isolation::{
            CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
            FILE_TRAVERSE,
        };
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        use windows_sys::Win32::System::Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
            ResumeThread, UpdateProcThreadAttribute, CREATE_NO_WINDOW, CREATE_SUSPENDED,
            CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTUPINFOEXW,
        };

        let app_container_name_w = to_wide_str(self.app_container_name);
        let mut sid = ensure_app_container_sid(
            &app_container_name_w,
            CreateAppContainerProfile,
            DeriveAppContainerSidFromAppContainerName,
        )?;

        let mut acl_guards = apply_traverse_acls(
            &[self.payload_dir, self.data_dir],
            sid.as_raw(),
            FILE_TRAVERSE | FILE_READ_ATTRIBUTES,
        )?;
        acl_guards.extend(apply_acl_tree(
            self.payload_dir,
            sid.as_raw(),
            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
        )?);
        acl_guards.extend(apply_acl_tree(
            self.data_dir,
            sid.as_raw(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE,
        )?);
        let mut stdin_read = WindowsHandle::new(std::ptr::null_mut());
        let mut stdin_write = WindowsHandle::new(std::ptr::null_mut());
        let mut stdout_read = WindowsHandle::new(std::ptr::null_mut());
        let mut stdout_write = WindowsHandle::new(std::ptr::null_mut());
        let mut stderr_read = WindowsHandle::new(std::ptr::null_mut());
        let mut stderr_write = WindowsHandle::new(std::ptr::null_mut());
        create_pipe_pair(&mut stdin_read, &mut stdin_write)?;
        create_pipe_pair(&mut stdout_read, &mut stdout_write)?;
        create_pipe_pair(&mut stderr_read, &mut stderr_write)?;

        let mut attr_size = 0usize;
        unsafe {
            let _ = InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut attr_size);
        }
        let mut attr_buf = vec![0u8; attr_size];
        let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        unsafe {
            if InitializeProcThreadAttributeList(attr_list, 2, 0, &mut attr_size) == 0 {
                return Err(McpError::Transport(format!(
                    "initialize process attribute list failed: {}",
                    last_error()
                )));
            }
        }

        let handle_list = [
            stdin_read.as_raw(),
            stdout_write.as_raw(),
            stderr_write.as_raw(),
        ];
        let mut security_capabilities = windows_sys::Win32::Security::SECURITY_CAPABILITIES {
            AppContainerSid: sid.as_raw(),
            Capabilities: std::ptr::null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        };

        unsafe {
            if UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handle_list.as_ptr() as *mut _,
                size_of::<[windows_sys::Win32::Foundation::HANDLE; 3]>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
            {
                DeleteProcThreadAttributeList(attr_list);
                return Err(McpError::Transport(format!(
                    "install handle list attribute failed: {}",
                    last_error()
                )));
            }
            if UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                &mut security_capabilities as *mut _ as *mut _,
                size_of::<windows_sys::Win32::Security::SECURITY_CAPABILITIES>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
            {
                DeleteProcThreadAttributeList(attr_list);
                return Err(McpError::Transport(format!(
                    "install AppContainer attribute failed: {}",
                    last_error()
                )));
            }
        }

        let mut environment_vars: Vec<(String, String)> = self
            .environment
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect();
        for name in [
            "LOCALAPPDATA",
            "PATH",
            "SystemDrive",
            "SystemRoot",
            "TEMP",
            "TMP",
            "WINDIR",
        ] {
            if let Some(value) = std::env::var_os(name) {
                if let Some(value) = value.to_str() {
                    environment_vars.push((name.to_string(), value.to_string()));
                }
            }
        }
        environment_vars.sort_by(|left, right| {
            left.0
                .to_ascii_lowercase()
                .cmp(&right.0.to_ascii_lowercase())
        });
        let environment = to_environment_block_owned(&environment_vars);
        let mut command_line = to_wide_str(&build_command_line(self.command, self.args));
        let application_name = to_wide_str(self.command);
        let mut current_directory = to_wide_os(self.payload_dir.as_os_str());

        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        let mut desktop = to_wide_str("winsta0\\default");
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attr_list;
        startup.StartupInfo.lpDesktop = desktop.as_mut_ptr();
        startup.StartupInfo.dwFlags = windows_sys::Win32::System::Threading::STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = stdin_read.as_raw();
        startup.StartupInfo.hStdOutput = stdout_write.as_raw();
        startup.StartupInfo.hStdError = stderr_write.as_raw();

        let mut process_info: PROCESS_INFORMATION = unsafe { zeroed() };
        unsafe {
            if CreateProcessW(
                application_name.as_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr() as *const _,
                current_directory.as_mut_ptr(),
                &startup.StartupInfo,
                &mut process_info,
            ) == 0
            {
                DeleteProcThreadAttributeList(attr_list);
                return Err(McpError::Transport(format!(
                    "create AppContainer backend failed: {}",
                    last_error()
                )));
            }

            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                let _ = windows_sys::Win32::System::Threading::TerminateProcess(
                    process_info.hProcess,
                    1,
                );
                let _ = CloseHandle(process_info.hThread);
                let _ = CloseHandle(process_info.hProcess);
                DeleteProcThreadAttributeList(attr_list);
                return Err(McpError::Transport(format!(
                    "create backend Job Object failed: {}",
                    last_error()
                )));
            }

            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
                || AssignProcessToJobObject(job, process_info.hProcess) == 0
            {
                let _ = windows_sys::Win32::System::JobObjects::TerminateJobObject(job, 1);
                let _ = CloseHandle(job);
                let _ = windows_sys::Win32::System::Threading::TerminateProcess(
                    process_info.hProcess,
                    1,
                );
                let _ = CloseHandle(process_info.hThread);
                let _ = CloseHandle(process_info.hProcess);
                DeleteProcThreadAttributeList(attr_list);
                return Err(McpError::Transport(format!(
                    "contain backend in Job Object failed: {}",
                    last_error()
                )));
            }

            if ResumeThread(process_info.hThread) == u32::MAX {
                let _ = windows_sys::Win32::System::JobObjects::TerminateJobObject(job, 1);
                let _ = CloseHandle(job);
                let _ = CloseHandle(process_info.hThread);
                let _ = CloseHandle(process_info.hProcess);
                DeleteProcThreadAttributeList(attr_list);
                return Err(McpError::Transport(format!(
                    "resume backend failed: {}",
                    last_error()
                )));
            }
            DeleteProcThreadAttributeList(attr_list);
            sid.preserve_profile();

            drop(stdin_read);
            drop(stdout_write);
            drop(stderr_write);

            Ok(WindowsSandboxedProcess {
                stdin: stdin_write,
                stdout: stdout_read,
                stderr: stderr_read,
                backend: WindowsBackendProcess {
                    process: WindowsHandle::new(process_info.hProcess),
                    job: WindowsHandle::new(job),
                    thread: WindowsHandle::new(process_info.hThread),
                    guards: WindowsSandboxGuards {
                        app_container_sid: Some(sid),
                        acl_guards,
                    },
                },
            })
        }
    }
}

#[cfg(windows)]
pub(super) struct WindowsSandboxedProcess {
    pub(super) stdin: WindowsHandle,
    pub(super) stdout: WindowsHandle,
    pub(super) stderr: WindowsHandle,
    pub(super) backend: WindowsBackendProcess,
}

#[cfg(windows)]
fn create_pipe_pair(read: &mut WindowsHandle, write: &mut WindowsHandle) -> Result<(), McpError> {
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::System::Pipes::CreatePipe;

    unsafe {
        let mut read_handle = std::ptr::null_mut();
        let mut write_handle = std::ptr::null_mut();
        let attrs = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: 1,
        };
        if CreatePipe(&mut read_handle, &mut write_handle, &attrs, 0) == 0 {
            return Err(McpError::Transport(format!(
                "create pipe failed: {}",
                last_error()
            )));
        }
        *read = WindowsHandle::new(read_handle);
        *write = WindowsHandle::new(write_handle);
        Ok(())
    }
}

#[cfg(windows)]
fn ensure_app_container_sid(
    name: &[u16],
    create: unsafe extern "system" fn(
        windows_sys::core::PCWSTR,
        windows_sys::core::PCWSTR,
        windows_sys::core::PCWSTR,
        *const windows_sys::Win32::Security::SID_AND_ATTRIBUTES,
        u32,
        *mut *mut core::ffi::c_void,
    ) -> i32,
    derive: unsafe extern "system" fn(
        windows_sys::core::PCWSTR,
        *mut *mut core::ffi::c_void,
    ) -> i32,
) -> Result<WindowsAppContainerSid, McpError> {
    unsafe {
        let mut sid: *mut core::ffi::c_void = std::ptr::null_mut();
        let hr = create(
            name.as_ptr(),
            name.as_ptr(),
            name.as_ptr(),
            std::ptr::null(),
            0,
            &mut sid,
        );
        if hr == 0 {
            return Ok(WindowsAppContainerSid {
                sid: sid as _,
                name: name.to_vec(),
                delete_profile_on_drop: true,
            });
        }
        if hr == 0x8007_00b7u32 as i32 {
            let hr = derive(name.as_ptr(), &mut sid);
            if hr != 0 {
                return Err(McpError::Transport(format!(
                    "derive AppContainer SID failed: {hr:#x}"
                )));
            }
            return Ok(WindowsAppContainerSid {
                sid: sid as _,
                name: name.to_vec(),
                delete_profile_on_drop: false,
            });
        }
        Err(McpError::Transport(format!(
            "create AppContainer profile failed: {hr:#x}"
        )))
    }
}

#[cfg(windows)]
fn apply_directory_acl(
    path: &Path,
    sid: windows_sys::Win32::Security::PSID,
    access_mask: u32,
) -> Result<WindowsDirectoryAclGuard, McpError> {
    apply_path_acl(
        path,
        sid,
        access_mask,
        windows_sys::Win32::Security::OBJECT_INHERIT_ACE
            | windows_sys::Win32::Security::CONTAINER_INHERIT_ACE,
    )
}

#[cfg(windows)]
fn apply_path_acl(
    path: &Path,
    sid: windows_sys::Win32::Security::PSID,
    access_mask: u32,
    inheritance: u32,
) -> Result<WindowsDirectoryAclGuard, McpError> {
    use std::mem::zeroed;
    use windows_sys::Win32::Security::Authorization::{
        BuildTrusteeWithSidW, GetNamedSecurityInfoW, SetEntriesInAclW, EXPLICIT_ACCESS_W,
        GRANT_ACCESS, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

    type Pacl = *mut ACL;

    let path = to_wide_os(path.as_os_str());
    unsafe {
        let mut original_dacl: Pacl = std::ptr::null_mut();
        let mut security_descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let status = GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut original_dacl,
            std::ptr::null_mut(),
            &mut security_descriptor,
        );
        if status != 0 {
            return Err(McpError::Transport(format!(
                "read directory security failed: {status}"
            )));
        }

        let mut access: EXPLICIT_ACCESS_W = zeroed();
        BuildTrusteeWithSidW(&mut access.Trustee, sid);
        access.grfAccessPermissions = access_mask;
        access.grfAccessMode = GRANT_ACCESS;
        access.grfInheritance = inheritance;

        let mut new_dacl: Pacl = std::ptr::null_mut();
        let status = SetEntriesInAclW(1, &access, original_dacl, &mut new_dacl);
        if status != 0 {
            let _ = windows_sys::Win32::Foundation::LocalFree(security_descriptor as _);
            return Err(McpError::Transport(format!(
                "build directory ACL failed: {status}"
            )));
        }

        let status = set_file_dacl(path.as_ptr(), new_dacl);
        let _ = windows_sys::Win32::Foundation::LocalFree(new_dacl as _);
        if status != 0 {
            let _ = windows_sys::Win32::Foundation::LocalFree(security_descriptor as _);
            return Err(McpError::Transport(format!(
                "apply ACL to '{}' failed: {status}",
                String::from_utf16_lossy(&path[..path.len().saturating_sub(1)])
            )));
        }

        Ok(WindowsDirectoryAclGuard {
            path,
            original_dacl,
            security_descriptor,
        })
    }
}

#[cfg(windows)]
unsafe fn set_file_dacl(path: *const u16, dacl: *mut windows_sys::Win32::Security::ACL) -> u32 {
    use std::mem::zeroed;
    use windows_sys::Win32::Security::{
        InitializeSecurityDescriptor, SetFileSecurityW, SetSecurityDescriptorDacl,
        DACL_SECURITY_INFORMATION, SECURITY_DESCRIPTOR,
    };

    let mut descriptor: SECURITY_DESCRIPTOR = zeroed();
    if InitializeSecurityDescriptor(&mut descriptor as *mut _ as _, 1) == 0
        || SetSecurityDescriptorDacl(&mut descriptor as *mut _ as _, 1, dacl, 0) == 0
        || SetFileSecurityW(
            path,
            DACL_SECURITY_INFORMATION,
            &mut descriptor as *mut _ as _,
        ) == 0
    {
        last_error()
    } else {
        0
    }
}

#[cfg(windows)]
fn apply_traverse_acls(
    roots: &[&Path],
    sid: windows_sys::Win32::Security::PSID,
    access_mask: u32,
) -> Result<Vec<WindowsDirectoryAclGuard>, McpError> {
    let mut ancestors = std::collections::BTreeSet::new();
    for root in roots {
        let mut current = root.parent();
        while let Some(path) = current {
            if path.parent().and_then(Path::parent).is_none() {
                break;
            }
            ancestors.insert(path.to_path_buf());
            current = path.parent();
        }
    }
    ancestors
        .into_iter()
        .map(|path| apply_path_acl(&path, sid, access_mask, 0))
        .collect()
}

#[cfg(windows)]
fn apply_acl_tree(
    root: &Path,
    sid: windows_sys::Win32::Security::PSID,
    directory_access_mask: u32,
    file_access_mask: u32,
) -> Result<Vec<WindowsDirectoryAclGuard>, McpError> {
    let mut guards = vec![apply_directory_acl(root, sid, directory_access_mask)?];
    if root.is_dir() {
        apply_acl_tree_children(root, sid, file_access_mask, &mut guards)?;
    }
    Ok(guards)
}

#[cfg(windows)]
fn apply_acl_tree_children(
    root: &Path,
    sid: windows_sys::Win32::Security::PSID,
    file_access_mask: u32,
    guards: &mut Vec<WindowsDirectoryAclGuard>,
) -> Result<(), McpError> {
    for entry in std::fs::read_dir(root)
        .map_err(|error| McpError::Transport(format!("read package directory failed: {error}")))?
    {
        let entry = entry
            .map_err(|error| McpError::Transport(format!("read package entry failed: {error}")))?;
        let file_type = entry.file_type().map_err(|error| {
            McpError::Transport(format!("inspect package entry failed: {error}"))
        })?;
        let path = entry.path();
        if file_type.is_symlink() {
            return Err(McpError::Transport(format!(
                "package symlinks are unsupported: {}",
                path.display()
            )));
        }
        if file_type.is_dir() {
            guards.push(apply_directory_acl(&path, sid, file_access_mask)?);
            apply_acl_tree_children(&path, sid, file_access_mask, guards)?;
        } else if file_type.is_file() {
            guards.push(apply_directory_acl(&path, sid, file_access_mask)?);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn to_wide_str(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

#[cfg(windows)]
fn to_wide_os(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

#[cfg(windows)]
fn build_command_line(command: &str, args: &[&str]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(quote_windows_argument(command));
    parts.extend(args.iter().map(|arg| quote_windows_argument(arg)));
    parts.join(" ")
}

#[cfg(windows)]
fn quote_windows_argument(argument: &str) -> String {
    if argument.is_empty() {
        return "\"\"".into();
    }
    if !argument.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return argument.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for ch in argument.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
                quoted.push('\\');
            }
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                quoted.push(ch);
            }
        }
    }
    if backslashes > 0 {
        quoted.extend(std::iter::repeat_n('\\', backslashes));
    }
    quoted.push('"');
    quoted
}

#[cfg(windows)]
fn to_environment_block_owned(environment: &[(String, String)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (name, value) in environment {
        block.extend(name.encode_utf16());
        block.push('=' as u16);
        block.extend(value.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(windows)]
fn last_error() -> u32 {
    unsafe { windows_sys::Win32::Foundation::GetLastError() }
}
