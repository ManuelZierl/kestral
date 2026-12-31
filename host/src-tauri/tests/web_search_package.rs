//! The Web Search example package: inspection, and Chat end to end through
//! its real stdio backend against a local fake SearXNG instance.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::json;
use sha2::{Digest, Sha256};

use app_host_kernel::ids::AppId;
use app_host_kernel::kernel::Kernel;
use app_host_kernel::primitives::grant::GrantOrigin;
use app_host_kernel::services::chrome::{
    ApprovalDecision, CapabilityApprovalPrompt, ChromeNotice, ChromeNoticeError,
    EventSubscriptionPrompt, GrantIssuancePrompt, TrustedChrome,
};
use host_lib::app_manager::AppManager;
use host_lib::config::HostConfigService;
use host_lib::surface_ui::SurfaceUiRegistry;

const APP_ID: &str = "com.ma-zierl.web-search";

fn package() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-search/dist")
}

#[test]
fn search_package_is_intact_and_requires_explicit_approval() {
    let path = package();
    let inspection = host_lib::package::inspect(&path).unwrap();
    assert!(inspection.installable, "{:?}", inspection.blocking_error);
    assert_eq!(inspection.artifact_types, ["web-sources"]);
    assert_eq!(inspection.config.len(), 1);
    let secrets: Vec<_> = inspection.secrets.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(secrets, ["brave_api_key"]);
    let document = host_lib::package::read_document(&path).unwrap();
    let granted: Vec<_> = document
        .consumer_grant_requests
        .iter()
        .map(|grant| {
            assert_eq!(grant.holder.as_str(), "chat");
            let request = serde_json::to_value(&grant.request).unwrap();
            assert_eq!(request["condition"], "requires-approval");
            request["scope"]["capability"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(granted, ["web.research", "web.search", "web.fetch"]);
}

/// Approves everything and counts per-use capability approvals.
#[derive(Default)]
struct ApprovingChrome {
    capability_prompts: Mutex<Vec<String>>,
}

impl TrustedChrome for ApprovingChrome {
    fn confirm_grant(&self, _prompt: GrantIssuancePrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }
    fn approve_capability(&self, prompt: CapabilityApprovalPrompt) -> ApprovalDecision {
        self.capability_prompts
            .lock()
            .unwrap()
            .push(prompt.capability.qualified_name());
        ApprovalDecision::Approved
    }
    fn confirm_event_subscriptions(&self, _prompt: EventSubscriptionPrompt) -> ApprovalDecision {
        ApprovalDecision::Approved
    }
    fn show_notice(&self, _notice: ChromeNotice) -> Result<(), ChromeNoticeError> {
        Ok(())
    }
}

const RESULTS: [(&str, &str, &str); 3] = [
    (
        "https://news.example/launch",
        "Launch report",
        "The mission launched today.",
    ),
    (
        "https://agency.example/update",
        "Agency update",
        "Telemetry is nominal.",
    ),
    (
        "https://blog.example/notes",
        "Observer notes",
        "Crowds watched the launch.",
    ),
];

/// A loopback SearXNG stand-in that records each request line.
fn fake_searxng() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let body = json!({"results": RESULTS
        .iter()
        .map(|(url, title, content)| json!({"url": url, "title": title, "content": content}))
        .collect::<Vec<_>>()})
    .to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            seen.lock().unwrap().push(line.trim_end().to_string());
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (address, requests)
}

fn source_id(url: &str, excerpt: &str) -> String {
    format!("{:x}", Sha256::digest(format!("{url}\n{excerpt}")))[..16].to_string()
}

#[test]
fn chat_cites_sources_from_the_configured_search_backend() {
    let node = std::process::Command::new("node")
        .arg("--version")
        .output()
        .expect("the Web Search backend requires `node` on PATH");
    assert!(node.status.success(), "`node --version` failed");
    let (searxng, requests) = fake_searxng();
    let ids: Vec<String> = RESULTS
        .iter()
        .map(|(url, _, excerpt)| source_id(url, excerpt))
        .collect();
    let fabricated = "0123456789abcdef";
    let answer = format!(
        "The mission launched today [src:{}], telemetry is nominal [src:{}] and crowds watched [src:{}]. Unverified [src:{fabricated}].",
        ids[0], ids[1], ids[2]
    );

    let chrome = Arc::new(ApprovingChrome::default());
    let mut kernel = Kernel::new(chrome.clone());
    host_lib::llm_provider::install_fake_llm_provider(
        &mut kernel,
        vec![
            json!({
                "message": {"role": "assistant", "content": "", "tool_calls": [{
                    "id": "call_search",
                    "type": "function",
                    "function": {
                        "name": "com_ma_zierl_web_search__web_search",
                        "arguments": json!({"query": "mission launch"}).to_string()
                    }
                }]},
                "finish_reason": "tool_calls"
            }),
            json!({"message": {"role": "assistant", "content": answer}, "finish_reason": "stop"}),
        ],
    )
    .unwrap();
    let scratch = std::env::temp_dir().join(format!("web-search-e2e-{}", uuid::Uuid::new_v4()));
    let chat_store = Arc::new(Mutex::new(
        host_lib::chat_store::ChatStore::new(scratch.join("chat.json")).unwrap(),
    ));
    let chat_manifest = host_lib::chat_app::chat_manifest_for_kernel(&kernel);
    install_parts(
        &mut kernel,
        chat_manifest,
        host_lib::chat_app::chat_handlers(chat_store),
        GrantOrigin::SystemBundled,
    )
    .unwrap();

    let config = Arc::new(Mutex::new(HostConfigService::default()));
    let mut manager = AppManager::new(
        scratch.join("installed-apps.json"),
        scratch.join("trust-store.json"),
        scratch.join("apps"),
        scratch.join("update-journal.json"),
        true,
    )
    .unwrap();
    manager.set_app_config_source(&config);
    let inspection = manager.inspect(&package()).unwrap();
    let mut surface_ui = SurfaceUiRegistry::new();
    manager
        .install(
            &mut kernel,
            &mut surface_ui,
            &inspection.staged_id,
            &inspection.package_digest,
            "2026-12-17T00:00:00Z",
        )
        .unwrap();
    let manifest = kernel
        .installed_app(&AppId::new(APP_ID))
        .expect("web search activates")
        .manifest
        .clone();
    config
        .lock()
        .unwrap()
        .update_app_config(
            APP_ID,
            &manifest,
            json!({
                "backend": "searxng", "searxng_url": searxng, "max_results": 3,
                "timeout_seconds": 5, "max_response_kib": 64, "max_page_characters": 2000
            })
            .as_object()
            .unwrap()
            .clone(),
        )
        .unwrap();

    let reply = drive_chat_message(&mut kernel, "What happened at the launch today?").unwrap();

    assert_eq!(reply.text, answer);
    assert_eq!(
        *chrome.capability_prompts.lock().unwrap(),
        [format!("{APP_ID}/web.search")]
    );
    assert_eq!(
        *requests.lock().unwrap(),
        ["GET /search?q=mission+launch&format=json HTTP/1.1"]
    );
    let [artifact] = reply.artifacts.as_slice() else {
        panic!("expected one attached artifact, got {:?}", reply.artifacts);
    };
    assert_eq!(artifact.artifact_type.as_str(), "web-sources");
    assert_eq!(artifact.provenance.produced_by.as_str(), APP_ID);
    assert_eq!(
        artifact.provenance.capability.capability.as_str(),
        "web.search"
    );
    assert_eq!(artifact.content["backend"], "searxng");
    let sources = artifact.content["sources"].as_array().unwrap();
    let attached: Vec<&str> = sources
        .iter()
        .map(|source| source["id"].as_str().unwrap())
        .collect();
    assert_eq!(attached, ids);
    for (source, (url, title, _)) in sources.iter().zip(RESULTS) {
        assert_eq!(source["url"], *url);
        assert_eq!(source["title"], *title);
        assert!(source["retrieved_at"]
            .as_str()
            .is_some_and(|at| !at.is_empty()));
    }
    for id in &ids {
        assert!(reply.text.contains(&format!("[src:{id}]")));
    }
    assert!(
        !attached.contains(&fabricated),
        "fabricated citation must not resolve"
    );
    let _ = std::fs::remove_dir_all(&scratch);
}

mod support;
use support::*;
