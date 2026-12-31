//! Signing in to a conforming MCP server with its own authorization server
//! (`host/demo-mcp-server/oauth-server.mjs`). Requires `node` in PATH.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use mcp_adapter::oauth::{self, AccessTokens, Authorization, Callback, Client, Http, SignInError};
use mcp_adapter::transport::RequestOptions;
use mcp_adapter::{McpClient, McpError, StreamableHttpTransport};

const REDIRECT: &str = "http://127.0.0.1:41739/callback";

struct Server {
    process: Child,
    url: String,
    browser: reqwest::blocking::Client,
}

impl Server {
    fn start() -> Self {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../host/demo-mcp-server/oauth-server.mjs"
        );
        let mut process = Command::new("node")
            .arg(script)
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
                .build()
                .unwrap(),
        }
    }

    fn http(&self) -> Http {
        Http::new(&self.endpoint(), |_| false).unwrap()
    }

    fn endpoint(&self) -> String {
        format!("{}/mcp", self.url)
    }

    fn control(&self, changes: Value) {
        self.browser
            .post(format!("{}/control", self.url))
            .json(&changes)
            .send()
            .unwrap();
    }

    fn state(&self) -> Value {
        self.browser
            .get(format!("{}/state", self.url))
            .send()
            .unwrap()
            .json()
            .unwrap()
    }

    /// What the owner does in the browser.
    fn answer(&self, page: &str, account: &str, answer: &str) -> Callback {
        let page = reqwest::Url::parse(page).unwrap();
        assert_eq!(self.browser.get(page.clone()).send().unwrap().status(), 200);
        let request = format!("?{}", page.query().unwrap());
        let response = self
            .browser
            .post(page)
            .form(&[
                ("request", request.as_str()),
                ("account", account),
                ("answer", answer),
            ])
            .send()
            .unwrap();
        let back = reqwest::Url::parse(response.headers()["location"].to_str().unwrap()).unwrap();
        assert!(back.as_str().starts_with(REDIRECT));
        Callback::from_query(back.query().unwrap())
    }

    fn sign_in(&self, account: &str, scopes: &[&str]) -> Authorization {
        let http = self.http();
        let discovery = oauth::discover(&http).unwrap();
        let client = oauth::register(&http, &discovery, REDIRECT).unwrap();
        let scopes = scopes.iter().map(|scope| scope.to_string()).collect();
        let pending = oauth::begin(discovery, client, scopes).unwrap();
        let callback = self.answer(&pending.url, account, "allow");
        pending.finish(&http, callback).unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Keeps one sign-in the way the host does.
struct Tokens {
    http: Http,
    current: Mutex<Authorization>,
    wanted: Mutex<Vec<String>>,
}

impl AccessTokens for Tokens {
    fn token(&self) -> Result<String, McpError> {
        Ok(self.current.lock().unwrap().access_token().into())
    }

    fn renew(&self, refused: &str) -> Result<String, McpError> {
        let mut current = self.current.lock().unwrap();
        if current.access_token() == refused {
            *current =
                oauth::refresh(&self.http, &current).map_err(|_| McpError::SignInRequired)?;
        }
        Ok(current.access_token().into())
    }

    fn needs_scopes(&self, scopes: &[String]) {
        *self.wanted.lock().unwrap() = scopes.to_vec();
    }
}

fn connect(server: &Server, authorization: Authorization) -> (Arc<Tokens>, McpClient) {
    let tokens = Arc::new(Tokens {
        http: server.http(),
        current: Mutex::new(authorization),
        wanted: Mutex::default(),
    });
    let transport =
        StreamableHttpTransport::with_access_tokens(&server.endpoint(), tokens.clone()).unwrap();
    (tokens, McpClient::connect(Box::new(transport)).unwrap())
}

fn whoami(client: &McpClient) -> Result<String, McpError> {
    client
        .call_tool(
            "whoami",
            &serde_json::Map::new(),
            &RequestOptions::with_timeout(std::time::Duration::from_secs(20)),
        )
        .map(|value| value.to_string())
}

#[test]
fn the_owner_signs_in_and_tools_use_the_account() {
    let server = Server::start();
    let http = server.http();
    let discovery = oauth::discover(&http).unwrap();
    // The challenge asks for less than the metadata lists.
    assert_eq!(discovery.scopes, ["notes:read"]);
    assert_eq!(discovery.resource, server.endpoint());

    let ada = server.sign_in("ada", &["notes:read"]);
    let grace = server.sign_in("grace", &["notes:read"]);
    assert!(ada.can_renew() && !ada.ends_soon());
    // Two sign-ins to one server never mix, also at the same time.
    let (_, ada) = connect(&server, ada);
    let (_, grace) = connect(&server, grace);
    std::thread::scope(|scope| {
        for (client, account) in [(&ada, "ada"), (&grace, "grace")] {
            scope.spawn(move || {
                for _ in 0..10 {
                    assert!(whoami(client).unwrap().contains(account));
                }
            });
        }
    });
}

#[test]
fn an_expired_token_is_renewed_once_for_requests_at_the_same_time() {
    let server = Server::start();
    server.control(json!({"lifetime": 1}));
    let authorization = server.sign_in("ada", &["notes:read"]);
    assert!(authorization.ends_soon());
    let (tokens, client) = connect(&server, authorization.clone());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    server.control(json!({"lifetime": 3600}));
    // The server ends the sign-in when an old refresh token comes twice.
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| assert!(whoami(&client).unwrap().contains("ada")));
        }
    });
    assert_eq!(server.state()["refreshes"], 1);
    let renewed = tokens.current.lock().unwrap().clone();
    assert!(renewed != authorization && !renewed.ends_soon());
    assert!(matches!(
        oauth::refresh(&server.http(), &authorization),
        Err(SignInError::Expired)
    ));
    assert!(matches!(whoami(&client), Err(McpError::SignInRequired)));
}

#[test]
fn a_refusal_a_withdrawal_and_the_end_are_told_apart() {
    let server = Server::start();
    let http = server.http();
    let discovery = oauth::discover(&http).unwrap();
    let client = oauth::register(&http, &discovery, REDIRECT).unwrap();
    let pending = oauth::begin(discovery, client, vec![]).unwrap();
    let callback = server.answer(&pending.url, "ada", "deny");
    let Err(SignInError::Refused(reason)) = pending.finish(&http, callback) else {
        panic!("a refusal is reported as one");
    };
    assert_eq!(reason, "The account owner said no.");

    let authorization = server.sign_in("ada", &["notes:read"]);
    let (_, client) = connect(&server, authorization.clone());
    assert!(oauth::revoke(&http, &authorization).unwrap());
    assert_eq!(
        server.state()["revoked"],
        json!(["refresh_token", "access_token"])
    );
    assert!(matches!(whoami(&client), Err(McpError::SignInRequired)));

    // The provider keeps the access, and the owner has to know.
    server.control(json!({"fail_revocation": true}));
    let authorization = server.sign_in("ada", &["notes:read"]);
    assert!(oauth::revoke(&http, &authorization).is_err());
    server.control(json!({"server": {"revocation_endpoint": null}}));
    let authorization = server.sign_in("ada", &["notes:read"]);
    assert!(!oauth::revoke(&http, &authorization).unwrap());
}

#[test]
fn a_tool_that_needs_more_access_says_which() {
    let server = Server::start();
    let (tokens, client) = connect(&server, server.sign_in("ada", &["notes:read"]));
    let text = json!({"text": "x"}).as_object().unwrap().clone();
    let Err(McpError::MoreAccessRequired { scopes }) = client.call_tool(
        "write_note",
        &text,
        &RequestOptions::with_timeout(std::time::Duration::from_secs(20)),
    ) else {
        panic!("the missing access is reported");
    };
    assert_eq!(scopes, ["notes:read", "notes:write"]);
    assert_eq!(*tokens.wanted.lock().unwrap(), scopes);
    let (_, client) = connect(
        &server,
        server.sign_in("ada", &["notes:read", "notes:write"]),
    );
    assert!(client
        .call_tool(
            "write_note",
            &text,
            &RequestOptions::with_timeout(std::time::Duration::from_secs(20))
        )
        .is_ok());
}

#[test]
fn a_client_with_a_secret_proves_itself() {
    let server = Server::start();
    server.control(json!({"server": {"token_endpoint_auth_methods_supported": null}}));
    let authorization = server.sign_in("ada", &["notes:read"]);
    assert!(oauth::refresh(&server.http(), &authorization).is_ok());

    // Without registration, the owner enters what the provider gave them.
    server.control(json!({"server": {"registration_endpoint": null}}));
    let http = server.http();
    let discovery = oauth::discover(&http).unwrap();
    assert!(matches!(
        oauth::register(&http, &discovery, REDIRECT),
        Err(SignInError::Unsupported(_))
    ));
    let client = Client::entered(&discovery, "unknown".into(), None, REDIRECT.into());
    let pending = oauth::begin(discovery, client, vec![]).unwrap();
    assert_eq!(
        reqwest::blocking::get(&pending.url).unwrap().status(),
        400,
        "the page refuses a client it does not know"
    );
}

#[test]
fn stored_sign_ins_can_be_read_again_and_nothing_else() {
    let server = Server::start();
    let authorization = server.sign_in("ada", &["notes:read"]);
    let stored = serde_json::to_string(&authorization).unwrap();
    assert!(serde_json::from_str::<Authorization>(&stored).unwrap() == authorization);
    let changed = stored.replacen('{', "{\"extra\":1,", 1);
    assert!(serde_json::from_str::<Authorization>(&changed).is_err());
}
