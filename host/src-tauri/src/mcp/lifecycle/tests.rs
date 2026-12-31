use super::*;
use crate::config::{self, McpServerConfigView};
use crate::tests::{build_test_host, startup_test_dir, StartupTestChrome};
use crate::{
    clear_mcp_http_auth_secret, delete_mcp_server, disconnect_mcp_server, upsert_mcp_server,
    HostState,
};
use app_host_kernel::kernel::Kernel;
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};

#[test]
fn cancelling_mcp_dial_or_approval_releases_the_slot_for_retry() {
    use app_host_kernel::services::chrome::{InstallApprovalDecision, InstallApprovalPrompt};
    use std::sync::mpsc;
    use std::time::Duration;

    struct BlockingChrome(mpsc::Sender<mpsc::Sender<()>>);
    impl TrustedChrome for BlockingChrome {
        fn confirm_install(&self, prompt: InstallApprovalPrompt) -> InstallApprovalDecision {
            let (release, wait) = mpsc::channel();
            self.0.send(release).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            StartupTestChrome.confirm_install(prompt)
        }
        fn confirm_grant(&self, _: GrantIssuancePrompt) -> ApprovalDecision {
            unreachable!()
        }
        fn approve_capability(&self, _: CapabilityApprovalPrompt) -> ApprovalDecision {
            unreachable!()
        }
        fn confirm_event_subscriptions(&self, _: EventSubscriptionPrompt) -> ApprovalDecision {
            unreachable!()
        }
        fn show_notice(&self, _: ChromeNotice) -> Result<(), ChromeNoticeError> {
            Ok(())
        }
    }

    let path = startup_test_dir("mcp-cancel");
    let host = build_test_host(path.clone()).unwrap();
    let (arrived, approval) = mpsc::channel();
    *host.kernel.lock().unwrap() = Kernel::new(Arc::new(BlockingChrome(arrived)));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let id = "cancel-test";
    let mut server = McpServerConfigView {
        id: id.into(),
        display_name: "Cancellation test".into(),
        transport: config::McpTransportConfig::StreamableHttp {
            url: format!("http://{}/mcp", listener.local_addr().unwrap()),
            authentication: config::McpHttpAuthentication::None,
        },
    };
    let state = || HostState::direct(&host);
    upsert_mcp_server(state(), server.clone()).unwrap();
    tauri::async_runtime::block_on(async {
        let connect = || {
            tokio::spawn(connect(
                host.kernel.clone(),
                host.config.clone(),
                host.mcp_connections.clone(),
                host.mcp_sign_ins.clone(),
                host.paths.root().to_path_buf(),
                id.into(),
                true,
            ))
        };
        let task = connect();
        let listener = tokio::net::TcpListener::from_std({
            listener.set_nonblocking(true).unwrap();
            listener
        })
        .unwrap();
        let (socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        assert!(upsert_mcp_server(state(), server.clone())
            .unwrap_err()
            .contains("busy"));
        assert!(delete_mcp_server(state(), id.into())
            .unwrap_err()
            .contains("busy"));
        assert!(clear_mcp_http_auth_secret(state(), id.into())
            .unwrap_err()
            .contains("busy"));
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        drop(socket);
        server.transport = config::McpTransportConfig::Stdio {
            command: "node".into(),
            args: vec![
                concat!(env!("CARGO_MANIFEST_DIR"), "/../demo-mcp-server/server.mjs").into(),
            ],
        };
        upsert_mcp_server(state(), server.clone()).unwrap();
        let task = connect();
        let release = approval.recv_timeout(Duration::from_secs(10)).unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        assert!(!host.mcp_connections.is_active(id).unwrap());
        assert!(!host
            .kernel
            .lock()
            .unwrap()
            .is_app_live(&mcp::app_id_for_server(id)));
        let retry = connect();
        approval
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .send(())
            .unwrap();
        retry.await.unwrap().unwrap();
        assert!(host
            .kernel
            .lock()
            .unwrap()
            .is_app_live(&mcp::app_id_for_server(id)));
        disconnect_mcp_server(state(), id.into()).await.unwrap();
        delete_mcp_server(state(), id.into()).unwrap();
    });
    drop(host);
    std::fs::remove_dir_all(path).unwrap();
}
