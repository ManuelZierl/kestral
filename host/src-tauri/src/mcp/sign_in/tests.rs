use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use reqwest::Url;
use serde_json::{json, Value};

use super::*;
use crate::config::McpServerConfigView;

/// `demo-mcp-server/oauth-server.mjs` and a browser that uses it.
struct Provider {
    process: Child,
    url: String,
    browser: reqwest::blocking::Client,
}

impl Provider {
    fn start() -> Self {
        let mut process = Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../demo-mcp-server/oauth-server.mjs"
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("node starts");
        let mut url = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        Self {
            process,
            url: url.trim().into(),
            browser: reqwest::blocking::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .unwrap(),
        }
    }

    fn control(&self, changes: Value) {
        let request = self.browser.post(format!("{}/control", self.url));
        request.json(&changes).send().unwrap();
    }

    fn state(&self) -> Value {
        let request = self.browser.get(format!("{}/state", self.url));
        request.send().unwrap().json().unwrap()
    }

    /// Answer the page as the owner. Returns where the browser goes next.
    fn answer(&self, page: &str, account: &str, answer: &str) -> Url {
        let page = Url::parse(page).unwrap();
        let query = format!("?{}", page.query().unwrap());
        let form = [
            ("request", query.as_str()),
            ("account", account),
            ("answer", answer),
        ];
        let response = self.browser.post(page).form(&form).send().unwrap();
        let location = response.headers()["location"].to_str().unwrap();
        Url::parse(location).unwrap()
    }

    fn server(&self, id: &str, client_id: Option<&str>) -> McpServerConfigView {
        McpServerConfigView {
            id: id.into(),
            display_name: id.into(),
            transport: McpTransportConfig::StreamableHttp {
                url: format!("{}/mcp", self.url),
                authentication: McpHttpAuthentication::OAuth {
                    client_id: client_id.map(Into::into),
                },
            },
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn host_with(servers: &[McpServerConfigView]) -> (Arc<Mutex<HostConfigService>>, Arc<McpSignIns>) {
    let mut config = HostConfigService::default();
    for server in servers {
        config.upsert_mcp_server(server.clone()).unwrap();
    }
    let config = Arc::new(Mutex::new(config));
    (config.clone(), Arc::new(McpSignIns::new(config)))
}

const PAGE: &str = "https://kestral.example/api/mcp-oauth/callback";

fn come_back(sign_ins: &McpSignIns, address: &Url) -> Page {
    assert!(address.as_str().starts_with(PAGE));
    sign_ins.complete(Callback::from_query(address.query().unwrap()))
}

fn status(sign_ins: &McpSignIns, server: &McpServerConfigView) -> McpSignInStatus {
    sign_ins.status(&server.id, &server.transport).unwrap()
}

#[test]
fn two_servers_are_signed_in_at_the_same_time_and_stay_apart() {
    let provider = Provider::start();
    let servers = [provider.server("one", None), provider.server("two", None)];
    let (config, sign_ins) = host_with(&servers);
    sign_ins.use_page(PAGE.into());
    let requests = servers
        .each_ref()
        .map(|server| sign_ins.start(&server.id).unwrap());
    assert_eq!(requests[0].scopes, ["notes:read"]);
    assert_eq!(requests[0].resource, format!("{}/mcp", provider.url));
    assert!(status(&sign_ins, &servers[0]).waiting);

    let two = provider.answer(&requests[1].url, "grace", "allow");
    let one = provider.answer(&requests[0].url, "ada", "allow");
    assert!(matches!(come_back(&sign_ins, &two), Page::SignedIn));
    assert!(status(&sign_ins, &servers[0]).waiting);
    assert!(matches!(come_back(&sign_ins, &one), Page::SignedIn));
    // An answer counts once, and made-up ones never.
    assert!(matches!(come_back(&sign_ins, &one), Page::Unknown));
    assert!(matches!(
        sign_ins.complete(Callback::from_query("state=&code=x")),
        Page::Unknown
    ));

    let token = |server: &McpServerConfigView| {
        let tokens = sign_ins.access_tokens(&server.id, &server.transport);
        tokens.unwrap().unwrap().token().unwrap()
    };
    assert_ne!(token(&servers[0]), token(&servers[1]));
    // Neither what the frontend gets nor the config file holds a token.
    let shown = format!(
        "{:?}{}",
        servers.each_ref().map(|server| status(&sign_ins, server)),
        serde_json::to_string(&config.lock().unwrap().get_host_config()).unwrap()
    );
    for server in &servers {
        assert!(!shown.contains(&token(server)));
    }
    assert!(!shown.contains("refresh-") && !shown.contains("client-"));

    // After a restart the stored sign-in is used, and one ends alone.
    let before = token(&servers[1]);
    let restarted = McpSignIns::new(config);
    assert!(restarted.sign_out("one").unwrap());
    assert_eq!(status(&restarted, &servers[0]).account, None);
    let two = restarted.access_tokens("two", &servers[1].transport);
    assert_eq!(two.unwrap().unwrap().token().unwrap(), before);
    assert_eq!(provider.state()["sign_ins"], 1);
}

#[test]
fn a_sign_in_that_goes_wrong_leaves_nothing_behind() {
    let provider = Provider::start();
    let server = provider.server("one", None);
    let (config, sign_ins) = host_with(std::slice::from_ref(&server));
    sign_ins.use_page(PAGE.into());

    let request = sign_ins.start("one").unwrap();
    let back = provider.answer(&request.url, "ada", "deny");
    let Page::Failed(reason) = come_back(&sign_ins, &back) else {
        panic!("a refusal is shown");
    };
    assert_eq!(
        reason,
        "The sign-in was refused: The account owner said no."
    );
    assert_eq!(status(&sign_ins, &server).error, Some(reason));

    // Cancelled before the browser came back.
    let request = sign_ins.start("one").unwrap();
    assert_eq!(status(&sign_ins, &server).error, None);
    sign_ins.cancel("one");
    let back = provider.answer(&request.url, "ada", "allow");
    assert!(matches!(come_back(&sign_ins, &back), Page::Unknown));

    // Only the newest page counts.
    let old = sign_ins.start("one").unwrap();
    let new = sign_ins.start("one").unwrap();
    let back = provider.answer(&old.url, "ada", "allow");
    assert!(matches!(come_back(&sign_ins, &back), Page::Unknown));

    // The owner changes the address while the page is open.
    let mut changed = server.clone();
    changed.transport = McpTransportConfig::StreamableHttp {
        url: format!("{}/other", provider.url),
        authentication: McpHttpAuthentication::OAuth { client_id: None },
    };
    let leaving = sign_ins.leaving("one").unwrap();
    config.lock().unwrap().upsert_mcp_server(changed).unwrap();
    sign_ins.forget(leaving);
    let back = provider.answer(&new.url, "ada", "allow");
    assert!(matches!(come_back(&sign_ins, &back), Page::Unknown));
    assert_eq!(config.lock().unwrap().mcp_sign_in("one").unwrap(), None);
    assert_eq!(provider.state()["sign_ins"], 0);

    provider.control(json!({"metadata_url": "http://192.168.0.1/metadata"}));
    config.lock().unwrap().upsert_mcp_server(server).unwrap();
    let error = sign_ins.start("one").unwrap_err();
    assert_eq!(
        error,
        "The server's sign-in details are not trustworthy: http://192.168.0.1/metadata is not HTTPS."
    );
}

#[test]
fn a_withdrawn_or_changed_access_is_noticed() {
    let provider = Provider::start();
    let server = provider.server("one", None);
    let (config, sign_ins) = host_with(std::slice::from_ref(&server));
    sign_ins.use_page(PAGE.into());
    let sign_in = || {
        let request = sign_ins.start("one").unwrap();
        let back = provider.answer(&request.url, "ada", "allow");
        assert!(matches!(come_back(&sign_ins, &back), Page::SignedIn));
        request.scopes
    };
    sign_in();
    let tokens = sign_ins
        .access_tokens("one", &server.transport)
        .unwrap()
        .unwrap();

    tokens.needs_scopes(&["notes:read".into(), "notes:write".into()]);
    let shown = status(&sign_ins, &server);
    assert_eq!(shown.missing_scopes, ["notes:read", "notes:write"]);
    // The next sign-in asks for it, with the client that is known already.
    assert_eq!(sign_in(), ["notes:read", "notes:write"]);
    assert_eq!(provider.state()["registrations"], 1);
    let shown = status(&sign_ins, &server);
    assert!(shown.missing_scopes.is_empty());
    assert_eq!(shown.account.unwrap().scopes, ["notes:read", "notes:write"]);

    let old = tokens.token().unwrap();
    let new = tokens.renew(&old).unwrap();
    assert_ne!(old, new);
    assert_eq!(tokens.renew(&old).unwrap(), new);
    let stored = config.lock().unwrap().mcp_sign_in("one").unwrap().unwrap();
    assert!(stored.contains(&new));

    provider.control(json!({"deny_tokens": true}));
    assert!(matches!(tokens.renew(&new), Err(McpError::SignInRequired)));
    assert!(matches!(tokens.token(), Err(McpError::SignInRequired)));
    assert_eq!(config.lock().unwrap().mcp_sign_in("one").unwrap(), None);
    let shown = status(&sign_ins, &server);
    assert_eq!((shown.account, shown.error.as_deref()), (None, Some(ENDED)));
    provider.control(json!({"deny_tokens": false}));
    sign_in();
    assert_eq!(status(&sign_ins, &server).error, None);

    // Deleting the server tells the provider, in the background.
    let open = provider.state()["sign_ins"].as_u64().unwrap();
    let leaving = sign_ins.leaving("one").unwrap();
    config.lock().unwrap().delete_mcp_server("one").unwrap();
    sign_ins.forget(leaving);
    let started = Instant::now();
    while provider.state()["sign_ins"] != open - 1 {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn on_this_computer_the_browser_returns_to_a_listener() {
    let provider = Provider::start();
    let server = provider.server("one", None);
    let entered = provider.server("entered", Some("client"));
    let (config, sign_ins) = host_with(&[server.clone(), entered.clone()]);
    let request = sign_ins.start("one").unwrap();
    let back = provider.answer(&request.url, "ada", "allow");
    assert_eq!(back.host_str(), Some("127.0.0.1"));

    let visit = |address: Url| provider.browser.get(address).send();
    let mut foreign = back.clone();
    foreign.set_query(Some("state=guess&error=x"));
    assert_eq!(visit(foreign).unwrap().status(), 404);
    assert!(status(&sign_ins, &server).waiting);
    let page = visit(back.clone()).unwrap();
    assert_eq!(page.status(), 200);
    assert_eq!(page.headers()["referrer-policy"], "no-referrer");
    assert!(page.text().unwrap().contains("You are signed in"));
    assert!(status(&sign_ins, &server).account.is_some());
    let started = Instant::now();
    while visit(back.clone()).is_ok() {
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(50));
    }

    // A provider that knows a client ID also knows exactly one address.
    config
        .lock()
        .unwrap()
        .put_mcp_http_auth_secret("entered", "its-secret".into())
        .unwrap();
    let request = sign_ins.start("entered").unwrap();
    let page = Url::parse(&request.url).unwrap();
    let sent: BTreeMap<_, _> = page.query_pairs().into_owned().collect();
    assert_eq!(sent["client_id"], "client");
    assert_eq!(sent["redirect_uri"], sign_ins.return_address());
    assert!(!request.url.contains("its-secret"));
    let mut other = entered.clone();
    other.id = "other".into();
    config.lock().unwrap().upsert_mcp_server(other).unwrap();
    assert!(sign_ins.start("other").unwrap_err().contains("41739"));
    sign_ins.cancel("entered");
}

#[test]
fn the_page_shows_what_a_provider_says_as_text() {
    let html = page_html(&Page::Failed("<script>\"&'".into()));
    assert!(html.contains("<p>&#60;script&#62;&#34;&#38;&#39;</p>"));
}
