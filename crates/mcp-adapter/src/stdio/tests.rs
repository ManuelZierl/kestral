use super::*;

#[test]
fn support_probe_never_claims_one_dimension_alone() {
    let support = native_backend_sandbox_support();

    assert_eq!(support.filesystem, support.network);
    assert_eq!(
        support.supports_sandboxed_execution(),
        support.filesystem.is_supported()
    );
    if let Some(reason) = support.filesystem.reason() {
        assert!(!reason.is_empty());
        #[cfg(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        assert!(reason.contains("Bubblewrap"));
    }
    #[cfg(windows)]
    assert_eq!(
        support.process_cleanup,
        ProcessTreeCleanupSupport::WindowsJobObjectKillOnClose
    );
    #[cfg(unix)]
    assert_eq!(
        support.process_cleanup,
        ProcessTreeCleanupSupport::UnixProcessGroupKill
    );
}

#[test]
fn sandboxed_policy_fails_closed_before_spawn() {
    let policy = NativeBackendLaunchPolicy::Sandboxed(
        NativeBackendSandboxRequest::deny_by_default_filesystem_and_network(),
    );
    let working_dir = std::env::temp_dir();

    let error = match StdioTransport::spawn_with_policy(
        "this-command-should-not-run",
        &[],
        Some(working_dir.as_path()),
        &[],
        policy,
    ) {
        Ok(_) => panic!("sandboxed launch should fail closed"),
        Err(error) => error,
    };

    assert!(matches!(
        error,
        McpError::Transport(message)
            if message.contains("this launch path is unsandboxed")
                && message.contains("filesystem=")
                && message.contains("network=")
    ));
}

#[test]
fn configured_sandbox_rejects_relative_script_paths() {
    let error = StdioTransport::spawn_sandboxed_stdio(
        std::env::current_exe().unwrap().to_str().unwrap(),
        &["server.mjs"],
        &std::env::temp_dir(),
    )
    .err()
    .expect("relative scripts must not silently escape the sandbox");
    assert!(error
        .to_string()
        .contains("requires absolute script and asset paths"));
}
