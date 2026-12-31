//! The only way sign-in requests leave: checked addresses, no redirects, small
//! answers.
use std::collections::BTreeSet;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oauth2::url::form_urlencoded::byte_serialize;
use reqwest::blocking::{Client, Response};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::{StatusCode, Url};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::{shown, Challenge, ClientAuth, SignInError};

/// Whether an address belongs to the public internet.
pub type IsPublic = fn(IpAddr) -> bool;

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER_BYTES: u64 = 256 * 1024;

pub struct Http {
    client: Client,
    endpoint: Url,
    /// Set when the MCP server is public: it must not make this computer send
    /// requests into its own network.
    public_only: Option<IsPublic>,
    checked_hosts: Arc<Mutex<BTreeSet<String>>>,
}

impl Http {
    /// Must not run on an asynchronous runtime thread.
    pub fn new(endpoint: &str, is_public: IsPublic) -> Result<Self, SignInError> {
        let endpoint = Url::parse(endpoint)
            .map_err(|_| SignInError::Untrusted("the server's address is malformed".into()))?;
        if endpoint.scheme() != "https" && !is_loopback(&endpoint) {
            return Err(SignInError::Unsupported(
                "Signing in needs a server address that starts with https.".into(),
            ));
        }
        let public = match addresses(&endpoint) {
            Some(found) => found.iter().all(|address| is_public(address.ip())),
            // Behind a proxy only the proxy may know names.
            None => true,
        };
        let public_only = public.then_some(is_public);
        let checked_hosts = Arc::default();
        let mut client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT);
        if let Some(is_public) = public_only {
            client = client.dns_resolver(Arc::new(PublicOnly {
                is_public,
                hosts: Arc::clone(&checked_hosts),
            }));
        }
        Ok(Self {
            client: client
                .build()
                .map_err(|_| SignInError::Unreachable("The HTTP client did not start.".into()))?,
            endpoint,
            public_only,
            checked_hosts,
        })
    }

    pub fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    /// An address the server named, if it may be used.
    pub(super) fn checked(&self, address: &str) -> Result<Url, SignInError> {
        let refused = |reason: &str| {
            Err(SignInError::Untrusted(format!(
                "{} {reason}",
                shown(address)
            )))
        };
        let Ok(url) = Url::parse(address) else {
            return refused("is not an address");
        };
        // A local server may keep its sign-in on the same computer.
        let local = is_loopback(&self.endpoint) && is_loopback(&url) && url.scheme() == "http";
        if url.scheme() != "https" && !local {
            return refused("is not HTTPS");
        }
        let Some(host) = url.host_str() else {
            return refused("names no computer");
        };
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return refused("holds parts that do not belong there");
        }
        if let Some(is_public) = self.public_only {
            // Names are checked when they are looked up for the request.
            let literal = host.trim_matches(['[', ']']).parse::<IpAddr>();
            if is_loopback(&url) || literal.is_ok_and(|address| !is_public(address)) {
                return refused("is in a private network");
            }
            self.checked_hosts
                .lock()
                .unwrap()
                .insert(host.to_ascii_lowercase());
        }
        Ok(url)
    }

    /// What the server answers to a request without a token.
    pub(super) fn challenge(&self) -> Result<Challenge, SignInError> {
        let request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": crate::protocol::LATEST_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "Kestral", "version": env!("CARGO_PKG_VERSION")},
            },
        });
        let response = self
            .client
            .post(self.endpoint.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .body(request.to_string())
            .send()
            .map_err(|error| unreachable(&self.endpoint, &error))?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(Challenge::default());
        }
        Ok(Challenge::from_headers(response.headers()).unwrap_or_default())
    }

    /// None when there is no such document.
    pub(super) fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<Option<T>, SignInError> {
        let url = self.checked(url.as_str())?;
        let response = self
            .client
            .get(url.clone())
            .header(ACCEPT, "application/json")
            .send()
            .map_err(|error| unreachable(&url, &error))?;
        if response.status().is_client_error() {
            return Ok(None);
        }
        parse(&url, response).map(Some)
    }

    pub(super) fn post_json<T: DeserializeOwned>(
        &self,
        url: Url,
        body: &Value,
    ) -> Result<T, SignInError> {
        let response = self
            .client
            .post(url.clone())
            .header(ACCEPT, "application/json")
            .json(body)
            .send()
            .map_err(|error| unreachable(&url, &error))?;
        parse(&url, response)
    }

    /// End one token (RFC 7009). The `oauth2` crate refuses a server on this
    /// computer here, so this request is written out.
    pub(super) fn revoke(
        &self,
        address: &Url,
        client: &super::Client,
        token: &str,
        kind: &str,
    ) -> Result<(), SignInError> {
        let mut form = vec![("token", token), ("token_type_hint", kind)];
        let mut request = self.client.post(address.clone());
        let secret = client.secret.as_deref();
        if let (ClientAuth::Basic, Some(secret)) = (client.auth, secret) {
            let encoded = |text: &str| byte_serialize(text.as_bytes()).collect::<String>();
            request = request.basic_auth(encoded(&client.id), Some(encoded(secret)));
        } else {
            form.push(("client_id", &client.id));
            form.extend(secret.map(|secret| ("client_secret", secret)));
        }
        let response = request
            .form(&form)
            .send()
            .map_err(|error| unreachable(address, &error))?;
        if response.status().is_success() {
            return Ok(());
        }
        // Some servers end a sign-in only through its refresh token.
        let status = response.status();
        let unsupported = serde_json::from_slice::<Value>(&read(address, response)?)
            .is_ok_and(|answer| answer["error"] == "unsupported_token_type");
        if unsupported {
            Ok(())
        } else {
            Err(answered(address, status))
        }
    }

    /// For the `oauth2` crate.
    pub(super) fn send_oauth(
        &self,
        request: oauth2::HttpRequest,
    ) -> Result<oauth2::HttpResponse, SignInError> {
        let url = self.checked(&request.uri().to_string())?;
        let request = reqwest::blocking::Request::try_from(request)
            .map_err(|_| SignInError::Untrusted("an address is malformed".into()))?;
        let response = self
            .client
            .execute(request)
            .map_err(|error| unreachable(&url, &error))?;
        if response.status().is_redirection() || response.status().is_server_error() {
            return Err(answered(&url, response.status()));
        }
        let mut answer = oauth2::http::Response::builder().status(response.status());
        if let Some(kind) = response.headers().get(CONTENT_TYPE) {
            answer = answer.header(CONTENT_TYPE, kind);
        }
        answer
            .body(read(&url, response)?)
            .map_err(|_| SignInError::Unreachable("The answer was unusable.".into()))
    }
}

/// Looks up the checked hosts and drops an answer inside a private network.
/// Other names, such as a proxy of this computer, resolve as always.
pub(super) struct PublicOnly {
    pub(super) is_public: IsPublic,
    pub(super) hosts: Arc<Mutex<BTreeSet<String>>>,
}

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let checked = self
            .hosts
            .lock()
            .unwrap()
            .contains(&name.as_str().to_ascii_lowercase());
        let found: Result<Vec<SocketAddr>, _> = (name.as_str(), 0)
            .to_socket_addrs()
            .map(|found| found.collect());
        let answer = match found {
            Ok(found) if checked && !found.iter().all(|address| (self.is_public)(address.ip())) => {
                Err("the name leads into a private network".into())
            }
            Ok(found) => Ok(Box::new(found.into_iter()) as Addrs),
            Err(error) => Err(error.into()),
        };
        Box::pin(std::future::ready(answer))
    }
}

pub fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    })
}

fn addresses(url: &Url) -> Option<Vec<SocketAddr>> {
    url.socket_addrs(|| None)
        .ok()
        .filter(|found| !found.is_empty())
}

fn parse<T: DeserializeOwned>(url: &Url, response: Response) -> Result<T, SignInError> {
    if !response.status().is_success() {
        return Err(answered(url, response.status()));
    }
    serde_json::from_slice(&read(url, response)?).map_err(|_| {
        SignInError::Unsupported(format!(
            "{} answered with something else than sign-in details.",
            host(url)
        ))
    })
}

fn read(url: &Url, response: Response) -> Result<Vec<u8>, SignInError> {
    let mut bytes = Vec::new();
    response
        .take(MAX_ANSWER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SignInError::Unreachable(format!("{} stopped answering.", host(url))))?;
    if bytes.len() as u64 > MAX_ANSWER_BYTES {
        return Err(SignInError::Untrusted(format!(
            "the answer of {} is too large",
            host(url)
        )));
    }
    Ok(bytes)
}

fn answered(url: &Url, status: StatusCode) -> SignInError {
    SignInError::Unreachable(format!(
        "{} answered with HTTP {}.",
        host(url),
        status.as_u16()
    ))
}

/// Never quotes the address: it can hold a code.
fn unreachable(url: &Url, error: &reqwest::Error) -> SignInError {
    let reason = if error.is_timeout() {
        "took too long to answer"
    } else {
        "could not be reached"
    };
    SignInError::Unreachable(format!("{} {reason}.", host(url)))
}

fn host(url: &Url) -> &str {
    url.host_str().unwrap_or("The server")
}
