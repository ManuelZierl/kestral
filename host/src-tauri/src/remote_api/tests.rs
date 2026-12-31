use super::*;
use std::collections::HashSet;
use std::time::Duration;

use app_host_kernel::ids::{AppId, CapabilityName, GrantId, RunId};
use app_host_kernel::primitives::capability::{CapabilityEffect, CapabilityRef};
use app_host_kernel::primitives::grant::{
    DataScope, GrantCondition, GrantDuration, GrantOrigin, GrantScope,
};
use futures_util::StreamExt;
use uuid::Uuid;

mod action_script;
mod contract;

/// Command names registered with `tauri::generate_handler!` in `lib.rs`.
fn tauri_command_handlers() -> Vec<String> {
    let source = include_str!("../lib.rs");
    let marker = "generate_handler![";
    let start = source.find(marker).expect("generate_handler! list present");
    let rest = &source[start + marker.len()..];
    let end = rest.find(']').expect("generate_handler! list closes");
    rest[..end]
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

/// Command names handled by `dispatch`: a string literal immediately
/// followed by `=>` or `|` is a match key. Argument-name and message
/// literals are followed by `)`/other punctuation, so they are excluded.
fn dispatched_commands() -> HashSet<String> {
    let file = include_str!("../remote_api.rs");
    let start = file
        .find("match command {")
        .expect("dispatch match present");
    let dispatch = &file[start..];
    let end = dispatch
        .find("struct ServerState")
        .expect("dispatch function ends before server state");
    let source = &dispatch[..end];
    match_keys(source)
}

fn match_keys(source: &str) -> HashSet<String> {
    let bytes = source.as_bytes();
    let mut keys = HashSet::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'"' {
            index += 1;
            continue;
        }
        let mut close = index + 1;
        while close < bytes.len() && bytes[close] != b'"' {
            close += 1;
        }
        if close >= bytes.len() {
            break;
        }
        let mut next = close + 1;
        while next < bytes.len() && bytes[next].is_ascii_whitespace() {
            next += 1;
        }
        let followed_by_arm = matches!(bytes.get(next), Some(b'|'))
            || (bytes.get(next) == Some(&b'=') && bytes.get(next + 1) == Some(&b'>'));
        if followed_by_arm {
            keys.insert(source[index + 1..close].to_string());
        }
        index = close + 1;
    }
    keys
}

#[test]
fn dispatch_covers_every_tauri_command() {
    let registered: HashSet<String> = tauri_command_handlers().into_iter().collect();
    let dispatched = dispatched_commands();
    let policy = include_str!("../remote_api.rs")
        .split_once("fn state_change_scopes(")
        .unwrap()
        .1
        .split_once("fn backend_default_root(")
        .unwrap()
        .0;
    assert_eq!(
        match_keys(policy),
        dispatched,
        "classify every command's refresh policy"
    );
    let missing: Vec<String> = registered.difference(&dispatched).cloned().collect();
    let extra: Vec<String> = dispatched.difference(&registered).cloned().collect();
    assert!(
        missing.is_empty(),
        "remote dispatch is missing commands registered in generate_handler!: {missing:?}"
    );
    assert!(
        extra.is_empty(),
        "remote dispatch exposes commands not registered in generate_handler!: {extra:?}"
    );
}

#[test]
fn desktop_and_remote_argument_keys_match() {
    use heck::ToLowerCamelCase;
    use syn::{visit::Visit, Expr, FnArg, Item, Lit, Pat, Stmt};

    // Parse the actual bindings. A rename on just one side must fail even
    // when both arguments deserialize to the same Rust type.
    #[derive(Default)]
    struct Keys(Vec<String>);
    impl<'ast> Visit<'ast> for Keys {
        fn visit_expr_macro(&mut self, expr: &'ast syn::ExprMacro) {
            if expr.mac.path.is_ident("done") {
                self.visit_expr(&expr.mac.parse_body::<Expr>().unwrap());
            }
        }
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let Expr::Path(path) = call.func.as_ref() {
                let optional = path.path.is_ident("optional_argument");
                if optional
                    || path
                        .path
                        .segments
                        .last()
                        .is_some_and(|s| s.ident == "argument")
                {
                    let Expr::Lit(key) = &call.args[1] else {
                        panic!("dynamic command argument")
                    };
                    let Lit::Str(name) = &key.lit else {
                        panic!("non-string command argument")
                    };
                    let optional = if optional { "?" } else { "" };
                    self.0.push(name.value() + optional);
                }
            }
            syn::visit::visit_expr_call(self, call);
        }
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            if call.method == "get"
                && matches!(call.receiver.as_ref(), Expr::Path(p) if p.path.is_ident("arguments"))
            {
                let Expr::Lit(key) = &call.args[0] else {
                    panic!("dynamic command argument")
                };
                let Lit::Str(name) = &key.lit else {
                    panic!("non-string command argument")
                };
                self.0.push(name.value());
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let desktop = syn::parse_file(include_str!("../lib.rs")).unwrap();
    let remote = syn::parse_file(include_str!("../remote_api.rs")).unwrap();
    let dispatch = remote
        .items
        .iter()
        .find_map(|item| match item {
            Item::Fn(f) if f.sig.ident == "dispatch" => Some(f),
            _ => None,
        })
        .unwrap();
    let Some(Stmt::Expr(Expr::Match(commands), _)) = dispatch.block.stmts.last() else {
        panic!("missing dispatch table")
    };
    for command in tauri_command_handlers() {
        let signature = desktop
            .items
            .iter()
            .find_map(|item| match item {
                Item::Fn(f) if f.sig.ident == command => Some(&f.sig),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing desktop signature: {command}"));
        let mut expected = Vec::new();
        for arg in &signature.inputs {
            let FnArg::Typed(arg) = arg else {
                panic!("unexpected receiver")
            };
            let Pat::Ident(name) = arg.pat.as_ref() else {
                panic!("unexpected argument")
            };
            // Tauri reads a missing `Option` as `None`; HTTP must do the same.
            let mut optional = "";
            if let syn::Type::Path(ty) = arg.ty.as_ref() {
                if ty.path.segments.last().is_some_and(|s| s.ident == "Option") {
                    optional = "?";
                }
                // Tauri injects state and handles; streams use SSE over HTTP.
                if ty.path.segments.last().is_some_and(|s| {
                    matches!(
                        s.ident.to_string().as_str(),
                        "HostState" | "AppHandle" | "Channel"
                    )
                }) {
                    continue;
                }
            }
            match name.ident.to_string().as_str() {
                // HTTP always selects authenticated surface routes itself.
                "remote" if command == "get_surface_ui" => (),
                key => expected.push(key.to_lower_camel_case() + optional),
            }
        }
        // HTTP correlates progress over the event stream instead of IPC Channels.
        if command == "submit_action_with_progress" {
            expected.push("requestId".into());
        }
        let arm = commands
            .arms
            .iter()
            .find(|arm| {
                matches!(&arm.pat,
                    Pat::Lit(key) if matches!(&key.lit, Lit::Str(s) if s.value() == command)
                )
            })
            .unwrap_or_else(|| panic!("missing remote arm: {command}"));
        let mut actual = Keys::default();
        actual.visit_expr(&arm.body);
        actual.0.sort();
        expected.sort();
        assert_eq!(actual.0, expected, "argument drift for {command}");
    }
}

fn chat_host() -> (PathBuf, Arc<Host>, Arc<RemoteEventHub>) {
    let path = std::env::temp_dir().join(format!("remote-chat-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    let events = Arc::new(RemoteEventHub::default());
    let pending = Arc::new(PendingApprovals::default());
    let notices = Arc::new(Mutex::new(
        TrustedNoticeStore::new(path.join("trusted-notices.json")).unwrap(),
    ));
    let chrome = Arc::new(RemoteChrome {
        sources: Default::default(),
        pending: pending.clone(),
        notices: notices.clone(),
        events: events.clone(),
        next_request_id: AtomicU64::new(0),
    });
    let paths =
        HostPaths::resolve_startup_from(path.clone(), std::iter::empty::<OsString>(), |_| None)
            .unwrap();
    let host = build_host(paths, chrome, pending, notices).unwrap();
    {
        let mut kernel = host.kernel.lock().unwrap();
        let manifest = crate::chat_app::chat_manifest_for_kernel(&kernel);
        let prepared = kernel
            .prepare_install_with_grant_origin(
                manifest,
                crate::chat_app::chat_handlers(host.chat_store.clone()),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    (path, host, events)
}

#[test]
fn remote_create_chat_thread_does_not_nest_async_runtimes() {
    let (path, host, events) = chat_host();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let value = runtime
        .block_on(dispatch(&host, &events, "create_chat_thread", Map::new()))
        .unwrap();

    assert!(value["id"].as_str().is_some());
    {
        let _held = host.kernel.lock().unwrap();
        let failure = runtime
            .block_on(dispatch(&host, &events, "list_artifacts", Map::new()))
            .unwrap_err();
        assert_eq!(json!(failure)["code"], "kernel_busy");
        assert_eq!(json!(failure)["retryable"], true);
        assert_eq!(
            json!(CommandError::from(failure.message))["retryable"],
            false
        );
    }
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn describing_app_data_never_waits_and_leaves_no_record() {
    let (path, host, events) = chat_host();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let describe = || {
        let arguments = json!({"resourceId": "app-data:com.example.tasks:tasks:record:one"});
        let arguments = arguments.as_object().unwrap().clone();
        runtime
            .block_on(dispatch(&host, &events, "get_app_data_entry", arguments))
            .unwrap()
    };
    let records = || host.kernel.lock().unwrap().records().len();
    let before = records();

    assert_eq!(describe(), json!({"state": "missing"}));
    {
        // Neither the kernel nor the app's own data operations hold it up.
        let _kernel = host.kernel.lock().unwrap();
        let _data = host.managed_data.lock().unwrap();
        assert_eq!(describe(), json!({"state": "unavailable"}));
    }
    assert_eq!(records(), before);
    assert_eq!(state_change_scopes("get_app_data_entry"), None);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn an_accepted_command_finishes_after_its_client_disconnects() {
    let (path, host, events) = chat_host();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        let mut request = Box::pin(run_command(
            host.clone(),
            events.clone(),
            None,
            "create_chat_thread".into(),
            Map::new(),
        ));
        assert!(futures_util::poll!(request.as_mut()).is_pending());
        // The HTTP server does exactly this when the connection closes.
        drop(request);
        tokio::time::timeout(Duration::from_secs(10), async {
            while events.since(0).unwrap().events.is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the command reports its state change without a client");
    });

    assert_eq!(host.chat_store.lock().unwrap().list_threads().len(), 1);
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

/// An unpaired backend for `https://kestral.example` on its own data.
fn server_state() -> (PathBuf, Arc<ServerState>) {
    let path = std::env::temp_dir().join(format!("remote-server-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    let events = Arc::new(RemoteEventHub::default());
    let pending = Arc::new(PendingApprovals::default());
    let notices = Arc::new(Mutex::new(
        TrustedNoticeStore::new(path.join("trusted-notices.json")).unwrap(),
    ));
    let chrome = Arc::new(RemoteChrome {
        sources: Default::default(),
        pending: pending.clone(),
        notices: notices.clone(),
        events: events.clone(),
        next_request_id: AtomicU64::new(0),
    });
    let paths =
        HostPaths::resolve_startup_from(path.clone(), std::iter::empty::<OsString>(), |_| None)
            .unwrap();
    let auth = RemoteOwnerAuth::open(
        paths.remote_owner_auth_path(),
        paths.remote_owner_pairing_path(),
        "https://kestral.example",
        None,
    )
    .unwrap();
    let state = Arc::new(ServerState {
        host: build_host(paths, chrome, pending, notices).unwrap(),
        events,
        auth: Mutex::new(auth),
        auth_revision: tokio::sync::watch::channel(0).0,
        allowed_origin: "https://kestral.example".into(),
        active_commands: AtomicUsize::new(0),
    });
    (path, state)
}

#[test]
fn a_stranger_learns_only_whether_and_where_to_sign_in() {
    let (path, state) = server_state();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let ask = |origin: &str| {
        let (parts, mut body) = Request::builder()
            .uri("/api/auth/status")
            .header("origin", origin)
            .body(Body::empty())
            .unwrap()
            .into_parts();
        runtime.block_on(async {
            let response = route_request(&state, parts, &mut body).await;
            let status = response.status();
            let shared = response
                .headers()
                .contains_key("access-control-allow-origin");
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            (status, shared, value)
        })
    };

    let (status, _, value) = ask("https://kestral.example");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        value,
        json!({"paired": false, "authenticated": false, "origin": "https://kestral.example"})
    );

    // Another site is told nothing, and its browser may not even read that.
    let (status, shared, value) = ask("https://elsewhere.example");
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!shared);
    assert_eq!(
        value,
        json!({"code": "origin_not_allowed", "message": "origin not allowed", "retryable": false})
    );

    drop(state);
    drop(runtime);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn a_response_that_leaves_the_request_body_unread_closes_the_connection_openly() {
    use std::io::{Read, Write};

    let (path, state) = server_state();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new().fallback(handle_request).with_state(state);
    let server = runtime.spawn(async move { axum::serve(listener, app).await });

    let respond = |path: &str, length: usize, sent: &str| {
        let mut connection = std::net::TcpStream::connect(address).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            connection,
            "POST {path} HTTP/1.1\r\nHost: kestral.example\r\nOrigin: https://kestral.example\r\nContent-Length: {length}\r\n\r\n{sent}"
        )
        .unwrap();
        let mut response = vec![0; 4096];
        let length = connection.read(&mut response).unwrap();
        String::from_utf8_lossy(&response[..length]).to_ascii_lowercase()
    };

    // A proxy may forward the headers first, so the refusal overtakes the body.
    let unread = respond("/api/invoke/list_apps", 2, "");
    assert!(unread.starts_with("http/1.1 401"), "{unread}");
    assert!(unread.contains("connection: close\r\n"), "{unread}");

    let body = r#"{"pairing_code":"wrong"}"#;
    let read = respond("/api/auth/register/start", body.len(), body);
    assert!(read.starts_with("http/1.1 401"), "{read}");
    assert!(!read.contains("connection: close"), "{read}");

    server.abort();
    drop(runtime);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn remote_compare_and_update_app_config_refuses_a_stale_write() {
    let path = std::env::temp_dir().join(format!("remote-config-cas-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    let events = Arc::new(RemoteEventHub::default());
    let pending = Arc::new(PendingApprovals::default());
    let notices = Arc::new(Mutex::new(
        TrustedNoticeStore::new(path.join("trusted-notices.json")).unwrap(),
    ));
    let chrome = Arc::new(RemoteChrome {
        sources: Default::default(),
        pending: pending.clone(),
        notices: notices.clone(),
        events: events.clone(),
        next_request_id: AtomicU64::new(0),
    });
    let paths =
        HostPaths::resolve_startup_from(path.clone(), std::iter::empty::<OsString>(), |_| None)
            .unwrap();
    let host = build_host(paths, chrome, pending, notices).unwrap();
    {
        let mut kernel = host.kernel.lock().unwrap();
        let manifest = crate::chat_app::chat_manifest_for_kernel(&kernel);
        let prepared = kernel
            .prepare_install_with_grant_origin(
                manifest,
                crate::chat_app::chat_handlers(host.chat_store.clone()),
                GrantOrigin::SystemBundled,
            )
            .unwrap();
        kernel.commit_install(prepared.await_approval()).unwrap();
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime
        .block_on(async {
            let initial = json!({ "max_iterations": 4 });
            let mut arguments = Map::new();
            arguments.insert("appId".into(), json!("chat"));
            arguments.insert("config".into(), initial.clone());
            assert_eq!(
                dispatch(&host, &events, "update_app_config", arguments).await?,
                initial
            );

            let changed = json!({ "max_iterations": 5 });
            let mut arguments = Map::new();
            arguments.insert("appId".into(), json!("chat"));
            arguments.insert("expectedConfig".into(), initial.clone());
            arguments.insert("config".into(), changed.clone());
            assert_eq!(
                dispatch(&host, &events, "compare_and_update_app_config", arguments).await?,
                json!({ "kind": "updated", "config": changed })
            );

            let mut arguments = Map::new();
            arguments.insert("appId".into(), json!("chat"));
            arguments.insert("expectedConfig".into(), initial);
            arguments.insert("config".into(), json!({ "max_iterations": 6 }));
            assert_eq!(
                dispatch(&host, &events, "compare_and_update_app_config", arguments).await?,
                json!({ "kind": "conflict", "current": changed })
            );
            Ok::<_, CommandError>(())
        })
        .unwrap();

    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn remote_mcp_server_save_does_not_nest_async_runtimes_or_poison_config() {
    let path = std::env::temp_dir().join(format!("remote-mcp-save-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    let events = Arc::new(RemoteEventHub::default());
    let pending = Arc::new(PendingApprovals::default());
    let notices = Arc::new(Mutex::new(
        TrustedNoticeStore::new(path.join("trusted-notices.json")).unwrap(),
    ));
    let chrome = Arc::new(RemoteChrome {
        sources: Default::default(),
        pending: pending.clone(),
        notices: notices.clone(),
        events: events.clone(),
        next_request_id: AtomicU64::new(0),
    });
    let paths =
        HostPaths::resolve_startup_from(path.clone(), std::iter::empty::<OsString>(), |_| None)
            .unwrap();
    let host = build_host(paths, chrome, pending, notices).unwrap();
    let server = crate::config::McpServerConfigView {
        id: "remote".into(),
        display_name: "Remote".into(),
        transport: crate::config::McpTransportConfig::StreamableHttp {
            url: "https://mcp.example/mcp".into(),
            authentication: crate::config::McpHttpAuthentication::StaticHeader {
                header_name: "Authorization".into(),
                value_prefix: "Bearer ".into(),
            },
        },
    };
    let mut arguments = Map::new();
    arguments.insert("server".into(), serde_json::to_value(server).unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let (saved, config) = runtime
        .block_on(async {
            let saved = dispatch(&host, &events, "upsert_mcp_server", arguments).await?;
            let config = dispatch(&host, &events, "get_host_config", Map::new()).await?;
            Ok::<_, CommandError>((saved, config))
        })
        .unwrap();

    assert_eq!(saved["id"], "remote");
    assert_eq!(config["mcp_servers"]["remote"]["display_name"], "Remote");
    assert!(!host.config.is_poisoned());
    drop(host);
    let _ = std::fs::remove_dir_all(path);
}

#[test]
fn remote_argument_contract_rejects_missing_and_malformed_values() {
    let mut arguments = Map::new();
    arguments.insert("threadId".into(), json!("thread-1"));
    assert_eq!(
        argument::<String>(&arguments, "threadId").unwrap(),
        "thread-1"
    );
    assert!(argument::<String>(&arguments, "requestId").is_err());
    arguments.insert("threadId".into(), json!(42));
    assert!(argument::<String>(&arguments, "threadId").is_err());
}

#[test]
fn remote_optional_arguments_accept_missing_and_null_values() {
    let mut arguments = Map::new();
    assert_eq!(
        optional_argument::<String>(&arguments, "apiKeySecretName").unwrap(),
        None
    );
    arguments.insert("apiKeySecretName".into(), Value::Null);
    assert_eq!(
        optional_argument::<String>(&arguments, "apiKeySecretName").unwrap(),
        None
    );
    arguments.insert("apiKeySecretName".into(), json!("secret"));
    assert_eq!(
        optional_argument::<String>(&arguments, "apiKeySecretName").unwrap(),
        Some("secret".into())
    );
}

#[test]
fn configured_data_dir_owns_backend_profile_metadata() {
    let current_dir = PathBuf::from("/service/working-directory");
    assert_eq!(
        backend_default_root(Some(OsString::from("/srv/kestral")), current_dir.clone()),
        PathBuf::from("/srv/kestral")
    );
    assert_eq!(
        backend_default_root(None, current_dir),
        PathBuf::from("/service/working-directory/host-data")
    );
}

#[test]
fn event_cursor_is_inclusive_and_ordered() {
    let events = RemoteEventHub::default();
    events.publish("one", &json!({ "n": 1 })).unwrap();
    events.publish("two", &json!({ "n": 2 })).unwrap();
    let batch = events.since(1).unwrap();
    assert_eq!(batch.instance_id, events.instance_id);
    assert_eq!(batch.oldest_sequence, 0);
    assert_eq!(batch.next_sequence, 2);
    assert_eq!(batch.events.len(), 1);
    assert_eq!(batch.events[0].sequence, 1);
    assert_eq!(batch.events[0].event, "two");
}

#[test]
fn event_hubs_identify_distinct_backend_processes() {
    let first = RemoteEventHub::default();
    let second = RemoteEventHub::default();

    assert_ne!(first.instance_id, second.instance_id);
    assert!(Uuid::parse_str(&first.instance_id).is_ok());
    assert!(Uuid::parse_str(&second.instance_id).is_ok());
}

#[test]
fn event_pressure_drops_streaming_before_trusted_chrome() {
    let events = RemoteEventHub::default();
    events.publish(CHROME_REQUEST_EVENT, &1_u64).unwrap();
    for sequence in 0..=MAX_EVENTS {
        events
            .publish("chat-stream:request", &json!({ "sequence": sequence }))
            .unwrap();
    }
    let batch = events.since(0).unwrap();
    assert_eq!(batch.events.len(), MAX_EVENTS);
    assert_eq!(batch.next_sequence, MAX_EVENTS as u64 + 2);
    assert!(batch
        .events
        .iter()
        .any(|event| event.event == CHROME_REQUEST_EVENT));
    assert!(batch
        .events
        .windows(2)
        .any(|pair| pair[1].sequence > pair[0].sequence + 1));
}

#[test]
fn event_stream_sends_initial_replay_then_wakes_for_new_events() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let events = Arc::new(RemoteEventHub::default());
        let stream = event_stream(events.clone(), 0);
        futures_util::pin_mut!(stream);

        assert!(stream.next().await.is_some());
        events.publish("next", &json!({ "n": 1 })).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), stream.next())
                .await
                .expect("stream wakes after publish")
                .is_some()
        );
    });
}

#[test]
fn state_change_notifications_exclude_read_commands() {
    assert_eq!(state_change_scopes("list_identities"), None);
    assert_eq!(state_change_scopes("list_apps"), None);
    assert_eq!(state_change_scopes("list_artifacts"), None);
    assert_eq!(
        state_change_scopes("send_chat_message"),
        Some(&["artifacts", "chat", "grants", "records"][..])
    );
    assert!(state_change_scopes("update_host_config")
        .unwrap()
        .contains(&"config"));
    for command in [
        "attach_chat_artifact",
        "set_chat_thread_profile",
        "set_chat_agent_engine",
        "remove_chat_contribution",
    ] {
        assert_eq!(
            state_change_scopes(command),
            Some(&["chat"][..]),
            "{command}"
        );
    }
    for command in ["put_mcp_http_auth_secret", "clear_mcp_http_auth_secret"] {
        assert_eq!(
            state_change_scopes(command),
            Some(&["config"][..]),
            "{command}"
        );
    }
    assert_eq!(
        state_change_scopes("revoke_publisher_key"),
        Some(&["publisher-trust"][..])
    );
    assert_eq!(
        state_change_scopes("rotate_mcp_export_token"),
        Some(&["mcp-export"][..])
    );
    for command in [
        "request_system_reset",
        "cancel_system_reset",
        "dismiss_system_reset_notice",
    ] {
        assert_eq!(
            state_change_scopes(command),
            Some(&["system-reset"][..]),
            "{command}"
        );
    }
    for command in [
        "create_routine",
        "update_routine",
        "delete_routine",
        "set_routine_paused",
        "test_routine",
        "resolve_routine_approval",
    ] {
        assert!(
            state_change_scopes(command).unwrap().contains(&"routines"),
            "{command}"
        );
    }
    assert_eq!(
        state_change_scopes("create_kestral_profile"),
        Some(&["profiles"][..])
    );
}

/// A forgotten refresh leaves every other browser on stale data, so a command
/// without scopes must either read, by name, or be listed here on purpose.
#[test]
fn commands_without_refresh_scopes_are_reads_or_deliberate_exceptions() {
    const READS: &[&str] = &["list_", "get_", "has_", "inspect_"];
    const EXCEPTIONS: &[&str] = &[
        // Reads whose names do not say so.
        "app_surface_events",
        "artifact_retention",
        "available_capabilities_for",
        "check_credential_store",
        "discover_connector_models_draft",
        "event_inbox_status",
        "ledger_records",
        "mcp_export_recent_activity",
        "mcp_gateway_status",
        "plan_managed_app_transition",
        "preview_routine",
        "search_chats",
        "test_connector_config",
        "validate_extension_context",
        // Each window keeps a missed request until its reader dismisses it.
        "dismiss_timed_out_request",
        // The usage page reads itself again while it is open.
        "allow_usage_over_budget",
        "clear_usage",
        "set_usage_budget",
        // Private to one surface or caller.
        "arm_microphone_capture",
        "close_surface",
        "drain_event_inbox",
        "export_portable_profile",
        "managed_data_request",
        "open_surface",
        "put_chat_import_part",
        "put_surface_file_part",
        "put_surface_state",
        // Ends in the result of the `connect_mcp_server` it stops.
        "cancel_mcp_connect",
        "cancel_mcp_sign_in",
        "start_mcp_sign_in",
        // Reported on their own event channel.
        "cancel_llm_oauth",
        // The composer that uploads it knows.
        "cancel_chat_image_upload",
        "put_chat_document_part",
        "cancel_chat_document",
        "resolve_approval",
        "resolve_install_approval",
        "resolve_llm_oauth_prompt",
        "start_llm_oauth",
    ];
    for command in tauri_command_handlers() {
        let reads = READS.iter().any(|prefix| command.starts_with(prefix));
        let excepted = EXCEPTIONS.contains(&command.as_str());
        assert!(
            state_change_scopes(&command).is_some() != (reads || excepted),
            "{command}: give it scopes in `state_change_scopes`, or list it here if no other view can go stale"
        );
    }
}

#[test]
fn remote_chrome_groups_one_apps_permissions_into_one_install_request() {
    let pending = Arc::new(PendingApprovals::default());
    let notice_path = std::env::temp_dir().join(format!("remote-notices-{}.json", Uuid::new_v4()));
    let chrome = Arc::new(RemoteChrome {
        sources: Default::default(),
        pending: pending.clone(),
        notices: Arc::new(Mutex::new(
            TrustedNoticeStore::new(notice_path.clone()).unwrap(),
        )),
        events: Arc::new(RemoteEventHub::default()),
        next_request_id: AtomicU64::new(0),
    });
    let grant = |capability: &str| GrantIssuancePrompt {
        app_id: AppId::new("notes"),
        app_display_name: "Notes".into(),
        scope: GrantScope::ExactCapability {
            provider: AppId::new("files"),
            capability: CapabilityName::new(capability),
        },
        data_scope: DataScope::None,
        condition: GrantCondition::Silent,
        duration: GrantDuration::NonExpiring,
        reason: format!("Use {capability}"),
    };
    let prompt = InstallApprovalPrompt {
        app_id: AppId::new("notes"),
        app_display_name: "Notes".into(),
        event: None,
        grants: vec![grant("read"), grant("write")],
    };

    let approval = std::thread::spawn(move || chrome.confirm_install(prompt));
    let request_id = (0..100)
        .find_map(|_| {
            let request = pending.pending_requests().into_iter().next();
            if request.is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            request
        })
        .map(|request| match request {
            ChromeRequest::InstallApproval {
                request_id, prompt, ..
            } => {
                assert_eq!(prompt.app_id, AppId::new("notes"));
                assert_eq!(prompt.grants.len(), 2);
                request_id
            }
            _ => panic!("remote chrome emitted a per-item request"),
        })
        .expect("install approval became pending");
    pending
        .resolve_install(request_id, None, vec![true, false])
        .unwrap();

    let decision = approval.join().unwrap();
    assert_eq!(
        decision.grant_decisions,
        vec![ApprovalDecision::Approved, ApprovalDecision::Denied]
    );
    let _ = std::fs::remove_file(notice_path);
}

#[test]
fn remote_chrome_replay_retains_only_a_capability_approval_wake_up_id() {
    let pending = Arc::new(PendingApprovals::default());
    let events = Arc::new(RemoteEventHub::default());
    let notice_path =
        std::env::temp_dir().join(format!("remote-capability-notices-{}.json", Uuid::new_v4()));
    let chrome = Arc::new(RemoteChrome {
        sources: Default::default(),
        pending: pending.clone(),
        notices: Arc::new(Mutex::new(
            TrustedNoticeStore::new(notice_path.clone()).unwrap(),
        )),
        events: events.clone(),
        next_request_id: AtomicU64::new(0),
    });
    let prompt = CapabilityApprovalPrompt {
        app_id: AppId::new("notes"),
        app_display_name: "Notes".into(),
        capability: CapabilityRef {
            provider: AppId::new("files"),
            capability: CapabilityName::new("write"),
        },
        capability_description: "Write a note".into(),
        effect: CapabilityEffect::ExternalWrite,
        input_summary: "{\n  \"secret\": \"do-not-replay\"\n}".into(),
        input_summary_truncated: false,
        data_scope: DataScope::None,
        grant_id: GrantId::new("grant-1"),
        run_id: RunId::new("run-1"),
        goal: "Save a note".into(),
        input: json!({"secret": "do-not-replay"})
            .as_object()
            .unwrap()
            .clone(),
    };

    let approval = std::thread::spawn(move || chrome.approve_capability(prompt));
    let request_id = (0..100)
        .find_map(|_| {
            let request = pending.pending_requests().into_iter().next();
            if request.is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            request
        })
        .map(|request| match request {
            ChromeRequest::CapabilityApproval { request_id, .. } => request_id,
            _ => panic!("remote chrome emitted the wrong request kind"),
        })
        .expect("capability approval became pending");

    let batch = (0..100)
        .find_map(|_| {
            let batch = events.since(0).unwrap();
            if batch
                .events
                .iter()
                .any(|event| event.event == CHROME_REQUEST_EVENT)
            {
                Some(batch)
            } else {
                std::thread::sleep(Duration::from_millis(5));
                None
            }
        })
        .expect("approval wake-up was published");
    let wake_up = batch
        .events
        .iter()
        .find(|event| event.event == CHROME_REQUEST_EVENT)
        .expect("approval wake-up was published");
    assert_eq!(wake_up.payload, json!(request_id));
    assert!(!serde_json::to_string(&batch)
        .unwrap()
        .contains("do-not-replay"));

    // The complete input is there on request, and only while it is needed.
    assert!(!serde_json::to_string(&pending.pending_requests())
        .unwrap()
        .contains("\"input\":"));
    assert_eq!(
        pending.input(request_id).unwrap()["secret"],
        "do-not-replay"
    );
    pending.resolve(request_id, false).unwrap();
    assert!(pending.input(request_id).is_none());
    assert_eq!(approval.join().unwrap(), ApprovalDecision::Denied);
    let _ = std::fs::remove_file(notice_path);
}

#[test]
fn a_finished_sign_in_is_not_replayed() {
    let session = |id: &str| id.to_string();
    for end in [
        OAuthPublicEvent::Completed {
            session_id: session("one"),
        },
        OAuthPublicEvent::Cancelled {
            session_id: session("one"),
        },
        OAuthPublicEvent::Failed {
            session_id: session("one"),
            message: "refused".into(),
        },
    ] {
        let events = RemoteEventHub::default();
        for id in ["one", "two"] {
            events
                .publish_oauth(&OAuthPublicEvent::Progress {
                    session_id: session(id),
                    message: "waiting".into(),
                })
                .unwrap();
        }
        events.publish_oauth(&end).unwrap();

        // The end itself stays for a page that still shows the dialog. A page
        // that never saw the session begin ignores it.
        let replay = events.since(0).unwrap().events;
        assert_eq!(replay.len(), 2);
        assert_eq!(replay[0].payload["session_id"], "two");
        assert_eq!(replay[1].payload, json!(end));
    }
}
