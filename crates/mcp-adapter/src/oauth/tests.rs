use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use serde_json::{json, Value};

use super::*;

fn public(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(address) if !address.is_private() && !address.is_loopback() && !address.is_link_local())
}

/// Answers GET requests from a table of paths, and everything else with 401.
/// `ORIGIN` in the table stands for the server's own address.
fn server(answers: Value) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", server.server_addr().to_ip().unwrap());
    let answers: BTreeMap<String, Value> =
        serde_json::from_str(&answers.to_string().replace("ORIGIN", &origin)).unwrap();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let (status, body) = match answers.get(request.url()) {
                Some(Value::String(location)) => {
                    let to = tiny_http::Header::from_bytes("Location", location.as_str()).unwrap();
                    let _ = request.respond(tiny_http::Response::empty(302).with_header(to));
                    continue;
                }
                Some(answer) => (200, answer.to_string()),
                None if request.method() == &tiny_http::Method::Get => (404, String::new()),
                None => (401, String::new()),
            };
            let _ =
                request.respond(tiny_http::Response::from_string(body).with_status_code(status));
        }
    });
    origin
}

fn resource(changes: Value) -> Value {
    merged(
        json!({"resource": "ORIGIN/mcp", "authorization_servers": ["ORIGIN/as"], "scopes_supported": ["a", "b c", "d"]}),
        changes,
    )
}

fn issuer(changes: Value) -> Value {
    merged(
        json!({
            "issuer": "ORIGIN/as",
            "authorization_endpoint": "ORIGIN/authorize",
            "token_endpoint": "ORIGIN/token",
            "code_challenge_methods_supported": ["S256"],
        }),
        changes,
    )
}

fn merged(mut base: Value, changes: Value) -> Value {
    base.as_object_mut()
        .unwrap()
        .extend(changes.as_object().unwrap().clone());
    base
}

const RESOURCE: &str = "/.well-known/oauth-protected-resource/mcp";
const ISSUER: &str = "/.well-known/oauth-authorization-server/as";

fn discovered(answers: Value) -> Result<Discovery, SignInError> {
    let origin = server(answers);
    discover(&Http::new(&format!("{origin}/mcp"), public).unwrap())
}

#[test]
fn the_challenge_is_found_among_others() {
    let mut headers = HeaderMap::new();
    headers.append(WWW_AUTHENTICATE, "Basic realm=\"x, y\"".parse().unwrap());
    headers.append(
        WWW_AUTHENTICATE,
        "bearer Resource_Metadata=\"https://a.example/m\", scope=\"files:read  a\\\"b\", error=insufficient_scope"
            .parse()
            .unwrap(),
    );
    let challenge = Challenge::from_headers(&headers).unwrap();
    assert_eq!(
        challenge.resource_metadata.as_deref(),
        Some("https://a.example/m")
    );
    assert_eq!(challenge.scopes, ["files:read"]);
    assert_eq!(challenge.error.as_deref(), Some("insufficient_scope"));
    headers.clear();
    headers.append(
        WWW_AUTHENTICATE,
        "Bearer scope=\"unfinished".parse().unwrap(),
    );
    assert_eq!(Challenge::from_headers(&headers), None);
}

#[test]
fn metadata_speaks_only_for_its_own_address() {
    let endpoint = Url::parse("https://a.example/team/mcp").unwrap();
    for resource in [
        "https://a.example/team/mcp",
        "https://a.example/team/",
        "https://A.example",
    ] {
        assert!(covers(resource, &endpoint), "{resource}");
    }
    for resource in [
        "https://a.example/team/mc",
        "https://a.example/other",
        "https://b.example/team/mcp",
        "http://a.example/team/mcp",
        "https://a.example:444/team/mcp",
        "https://a.example/team/mcp?x",
        "a.example",
    ] {
        assert!(!covers(resource, &endpoint), "{resource}");
    }
}

#[test]
fn metadata_is_looked_for_in_the_order_of_the_specification() {
    let paths =
        |urls: Vec<Url>| -> Vec<String> { urls.iter().map(|url| url.path().to_string()).collect() };
    let url = Url::parse("https://a.example/tenant/").unwrap();
    assert_eq!(
        paths(issuer_metadata(&url)),
        [
            "/.well-known/oauth-authorization-server/tenant",
            "/.well-known/openid-configuration/tenant",
            "/tenant/.well-known/openid-configuration"
        ]
    );
    let root = Url::parse("https://a.example").unwrap();
    assert_eq!(
        paths(issuer_metadata(&root)),
        [
            "/.well-known/oauth-authorization-server",
            "/.well-known/openid-configuration"
        ]
    );
    assert_eq!(
        paths(well_known(&url, "oauth-protected-resource")),
        [
            "/.well-known/oauth-protected-resource/tenant",
            "/.well-known/oauth-protected-resource"
        ]
    );
}

#[test]
fn a_public_server_cannot_point_into_the_private_network() {
    let http = Http::new("https://93.184.216.34/mcp", public).unwrap();
    for address in [
        "http://accounts.example",
        "https://10.0.0.1/x",
        "https://127.0.0.1/x",
        "http://127.0.0.1/x",
        "https://localhost/x",
        "https://[::1]/x",
        "https://169.254.169.254/latest",
        "https://user@accounts.example/",
        "https://accounts.example/#x",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "",
    ] {
        assert!(http.checked(address).is_err(), "{address}");
    }
    assert!(http.checked("https://accounts.example/x").is_ok());
    // A server at home may sign in at home.
    let home = Http::new("https://192.168.1.4/mcp", public).unwrap();
    assert!(home.checked("https://192.168.1.5/login").is_ok());
    assert!(home.checked("http://192.168.1.5/login").is_err());
    assert!(Http::new("http://192.168.1.4/mcp", public).is_err());
}

#[test]
fn a_name_that_leads_into_the_private_network_is_not_followed() {
    use reqwest::dns::Resolve;
    let resolver = super::http::PublicOnly {
        is_public: public,
        hosts: Arc::new(std::sync::Mutex::new(["localhost".to_string()].into())),
    };
    let look_up = |resolver: &super::http::PublicOnly| {
        let mut answer = resolver.resolve("LOCALHOST".parse().unwrap());
        let waker = std::task::Waker::noop();
        match answer
            .as_mut()
            .poll(&mut std::task::Context::from_waker(waker))
        {
            std::task::Poll::Ready(answer) => answer.is_ok(),
            std::task::Poll::Pending => panic!("the lookup is immediate"),
        }
    };
    assert!(!look_up(&resolver));
    // A proxy of this computer is not an address the server named.
    resolver.hosts.lock().unwrap().clear();
    assert!(look_up(&resolver));
}

#[test]
fn discovery_takes_scopes_from_metadata_without_a_challenge() {
    let found = discovered(json!({ RESOURCE: resource(json!({})), ISSUER: issuer(json!({})) }));
    let found = found.unwrap();
    assert_eq!(found.scopes, ["a", "d"]);
    assert!(!found.can_register());
    // The OpenID address works too, and metadata of the whole origin.
    let found = discovered(json!({
        "/.well-known/oauth-protected-resource": resource(json!({"resource": "ORIGIN", "scopes_supported": null})),
        "/as/.well-known/openid-configuration": issuer(json!({})),
    }))
    .unwrap();
    assert!(found.scopes.is_empty());
}

#[test]
fn metadata_that_does_not_fit_together_is_refused() {
    let cases: [(&str, Value, Value); 8] = [
        (
            "another resource",
            json!({"resource": "https://b.example/mcp"}),
            json!({}),
        ),
        (
            "an insecure issuer",
            json!({"authorization_servers": ["http://b.example"]}),
            json!({}),
        ),
        (
            "another issuer",
            json!({}),
            json!({"issuer": "https://b.example"}),
        ),
        (
            "a script as a page",
            json!({}),
            json!({"authorization_endpoint": "javascript:alert(1)"}),
        ),
        (
            "an insecure token address",
            json!({}),
            json!({"token_endpoint": "http://b.example/token"}),
        ),
        ("no issuer", json!({"authorization_servers": []}), json!({})),
        (
            "no PKCE",
            json!({}),
            json!({"code_challenge_methods_supported": []}),
        ),
        (
            "only plain PKCE",
            json!({}),
            json!({"code_challenge_methods_supported": ["plain"]}),
        ),
    ];
    for (name, resource_changes, issuer_changes) in cases {
        let answers =
            json!({ RESOURCE: resource(resource_changes), ISSUER: issuer(issuer_changes) });
        assert!(discovered(answers).is_err(), "{name}");
    }
    // A redirect is not followed, whatever it leads to.
    let answers = json!({ RESOURCE: "/elsewhere", "/elsewhere": resource(json!({})), ISSUER: issuer(json!({})) });
    assert!(discovered(answers).is_err());
    let answers = json!({ RESOURCE: resource(json!({"padding": "x".repeat(300_000)})), ISSUER: issuer(json!({})) });
    assert!(matches!(
        discovered(answers),
        Err(SignInError::Untrusted(_))
    ));
}

#[test]
fn the_answer_must_belong_to_this_sign_in_and_server() {
    let answers = json!({ RESOURCE: resource(json!({})), ISSUER: issuer(json!({"authorization_response_iss_parameter_supported": true})) });
    let origin = server(answers);
    let http = Http::new(&format!("{origin}/mcp"), public).unwrap();
    let pending = || {
        let discovery = discover(&http).unwrap();
        let client = Client::entered(
            &discovery,
            "id".into(),
            None,
            "http://127.0.0.1:1/callback".into(),
        );
        begin(discovery, client, vec!["a".into()]).unwrap()
    };
    let finish = |change: &dyn Fn(&mut Callback)| {
        let pending = pending();
        let mut callback = Callback {
            state: pending.state.clone(),
            code: Some("code".into()),
            iss: Some(format!("{origin}/as")),
            ..Callback::default()
        };
        change(&mut callback);
        pending.finish(&http, callback).err().unwrap()
    };
    let untrusted = |error| matches!(error, SignInError::Untrusted(_));
    assert!(untrusted(finish(&|callback| callback.state = "x".into())));
    assert!(untrusted(finish(&|callback| callback.iss = None)));
    assert!(untrusted(finish(
        &|callback| callback.iss = Some("https://b.example".into())
    )));
    assert!(untrusted(finish(&|callback| callback.code = None)));
    let SignInError::Refused(text) = finish(&|callback| {
        callback.error = Some("access_denied".into());
        callback.error_description = Some(format!("No\n{}", "x".repeat(900)));
    }) else {
        panic!("a refusal is reported as one");
    };
    assert!(text.starts_with("Nox") && text.len() == MAX_ERROR_CHARS);
    assert_ne!(pending().state, pending().state);
}
