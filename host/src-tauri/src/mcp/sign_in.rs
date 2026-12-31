//! The owner's sign-ins at tool servers. `mcp_adapter::oauth` speaks the
//! protocol; this module keeps the result in the credential store, renews it,
//! and receives the browser on its way back.
//!
//! Signing in only lets Kestral reach the server as that account. Connecting
//! and allowing tools stay separate decisions.
//!
//! No request runs under the config lock or `state`. `ServerTokens::turn` is
//! held during a renewal and is always taken first.
mod listener;
mod page;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use mcp_adapter::oauth::{
    self, AccessTokens, Authorization, Callback, Client, Http, PendingSignIn, SignInError,
};
use mcp_adapter::McpError;
use serde::Serialize;
use uuid::Uuid;

use crate::config::{HostConfigService, McpHttpAuthentication, McpTransportConfig};
use crate::git_source::is_public_ip;

pub(crate) use page::{html as page_html, Page, HEADERS as PAGE_HEADERS};

/// How long the owner has for the page.
const PAGE_LIFETIME: Duration = Duration::from_secs(10 * 60);
const ENDED: &str = "The sign-in has ended. Sign in again.";

/// What the owner agrees to before the page opens.
#[derive(Debug, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpSignInRequest {
    pub url: String,
    /// The address the access is for.
    pub resource: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpSignInStatus {
    pub account: Option<McpSignedIn>,
    /// The page is open and unanswered.
    pub waiting: bool,
    pub error: Option<String>,
    /// Access that a tool asked for and the sign-in does not give.
    pub missing_scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct McpSignedIn {
    pub issuer: String,
    pub scopes: Vec<String>,
}

pub(crate) struct McpSignIns {
    config: Arc<Mutex<HostConfigService>>,
    /// Where the browser returns to when the host serves its own page. Without
    /// it, the browser is on this computer and returns to a listener.
    page: OnceLock<String>,
    state: Mutex<BTreeMap<String, Server>>,
}

#[derive(Default)]
struct Server {
    tokens: Option<Arc<ServerTokens>>,
    attempt: Option<Attempt>,
    error: Option<String>,
}

struct Attempt {
    id: Uuid,
    started: Instant,
    /// Taken by the first answer.
    pending: Option<PendingSignIn>,
}

/// One server as it was when the sign-in began.
#[derive(Clone)]
struct Target {
    server_id: String,
    transport: McpTransportConfig,
    url: String,
    client_id: Option<String>,
}

impl McpSignIns {
    pub(crate) fn new(config: Arc<Mutex<HostConfigService>>) -> Self {
        Self {
            config,
            page: OnceLock::new(),
            state: Mutex::default(),
        }
    }

    /// Receive the browser at a page of the host's own server.
    pub(crate) fn use_page(&self, address: String) {
        let _ = self.page.set(address);
    }

    /// The address a provider must know for a client ID the owner enters.
    pub(crate) fn return_address(&self) -> String {
        self.page
            .get()
            .cloned()
            .unwrap_or_else(|| listener::address(listener::PORT))
    }

    /// Find out where to sign in and prepare the page. Blocks.
    pub(crate) fn start(self: &Arc<Self>, server_id: &str) -> Result<McpSignInRequest, String> {
        let target = self.target(server_id)?;
        self.config()?.require_credential_store()?;
        let attempt = Uuid::new_v4();
        {
            let mut state = held(&self.state);
            let server = state.entry(server_id.to_string()).or_default();
            server.error = None;
            server.attempt = Some(Attempt {
                id: attempt,
                started: Instant::now(),
                pending: None,
            });
        }
        let prepared = self.prepare(&target);
        let mut state = held(&self.state);
        let server = state.entry(server_id.to_string()).or_default();
        if server.attempt.as_ref().map(|current| current.id) != Some(attempt) {
            return Err("The sign-in was cancelled.".into());
        }
        let (pending, listener) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                server.attempt = None;
                return Err(sentence(&error));
            }
        };
        let request = McpSignInRequest {
            url: pending.url.clone(),
            resource: pending.resource().into(),
            scopes: pending.scopes().to_vec(),
        };
        server.attempt = Some(Attempt {
            id: attempt,
            started: Instant::now(),
            pending: Some(pending),
        });
        drop(state);
        if let Some(listener) = listener {
            let sign_ins = Arc::clone(self);
            std::thread::spawn(move || listener::serve(&listener, &sign_ins, attempt));
        }
        Ok(request)
    }

    #[allow(clippy::type_complexity)]
    fn prepare(
        &self,
        target: &Target,
    ) -> Result<(PendingSignIn, Option<tiny_http::Server>), SignInError> {
        let http = Http::new(&target.url, is_public_ip)?;
        let discovery = oauth::discover(&http)?;
        let (listener, address) = match self.page.get() {
            Some(address) => (None, address.clone()),
            None => {
                // A provider that knows a client ID also knows one address.
                let (listener, address) = listener::bind(target.client_id.is_some())?;
                (Some(listener), address)
            }
        };
        let current = self
            .tokens(&target.server_id)
            .map_err(SignInError::Unreachable)?;
        let known = current.authorization();
        let client = match (&target.client_id, &known) {
            (Some(id), _) => {
                let secret = self
                    .config()
                    .and_then(|config| config.mcp_client_secret(&target.server_id))
                    .map_err(SignInError::Unreachable)?;
                Client::entered(&discovery, id.clone(), secret, address)
            }
            (None, Some(known))
                if known.issuer == discovery.issuer()
                    && known.client().redirect_uri() == address =>
            {
                known.client().clone()
            }
            _ => oauth::register(&http, &discovery, &address)?,
        };
        // Signing in again must not lose access, and adds what was missing.
        let mut scopes = discovery.scopes.clone();
        let earlier = known.map(|known| known.scopes).unwrap_or_default();
        for scope in earlier.into_iter().chain(current.missing_scopes()) {
            if !scopes.contains(&scope) {
                scopes.push(scope);
            }
        }
        Ok((oauth::begin(discovery, client, scopes)?, listener))
    }

    pub(crate) fn cancel(&self, server_id: &str) {
        if let Some(server) = held(&self.state).get_mut(server_id) {
            server.attempt = None;
        }
    }

    /// The browser came back. Blocks, and returns the page to show there.
    pub(crate) fn complete(&self, callback: Callback) -> Page {
        let taken = held(&self.state)
            .iter_mut()
            .find_map(|(server_id, server)| {
                let attempt = server.attempt.as_mut()?;
                let ours = attempt.pending.as_ref()?.state == callback.state
                    && attempt.started.elapsed() < PAGE_LIFETIME;
                ours.then(|| (server_id.clone(), attempt.id, attempt.pending.take()))
            });
        let Some((server_id, attempt, Some(pending))) = taken else {
            return Page::Unknown;
        };
        let result = self.target(&server_id).and_then(|target| {
            let http = Http::new(&target.url, is_public_ip).map_err(|error| sentence(&error))?;
            let authorization = pending
                .finish(&http, callback)
                .map_err(|error| sentence(&error))?;
            let tokens = self.tokens(&server_id)?;
            let _turn = held(&tokens.turn);
            // Cancelled meanwhile, or the server is not the same any more.
            let stored = if self.is_current(&server_id, attempt) && tokens.target_is(&target) {
                tokens.keep(Some(authorization.clone()))
            } else {
                Err("The sign-in was cancelled.".into())
            };
            if stored.is_err() {
                let _ = oauth::revoke(&http, &authorization);
            }
            stored
        });
        let mut state = held(&self.state);
        if let Some(server) = state.get_mut(&server_id) {
            if server.attempt.as_ref().map(|current| current.id) == Some(attempt) {
                server.attempt = None;
                server.error = result.as_ref().err().cloned();
            }
        }
        match result {
            Ok(()) => Page::SignedIn,
            Err(error) => Page::Failed(error),
        }
    }

    fn is_current(&self, server_id: &str, attempt: Uuid) -> bool {
        held(&self.state)
            .get(server_id)
            .and_then(|server| server.attempt.as_ref())
            .is_some_and(|current| current.id == attempt)
    }

    /// Whether the page of `attempt` can still be answered.
    fn waits(&self, attempt: Uuid) -> bool {
        held(&self.state).values().any(|server| {
            server.attempt.as_ref().is_some_and(|current| {
                current.id == attempt
                    && current.pending.is_some()
                    && current.started.elapsed() < PAGE_LIFETIME
            })
        })
    }

    /// Forget the sign-in here, then tell the provider. Blocks. Returns whether
    /// the provider confirmed the end.
    pub(crate) fn sign_out(&self, server_id: &str) -> Result<bool, String> {
        self.cancel(server_id);
        let target = self.target(server_id)?;
        let tokens = self.tokens(server_id)?;
        let _turn = held(&tokens.turn);
        let Some(authorization) = tokens.authorization() else {
            return Ok(true);
        };
        tokens.keep(None)?;
        if let Some(server) = held(&self.state).get_mut(server_id) {
            server.error = None;
        }
        Ok(end(&target.url, &authorization))
    }

    /// None for a server without a sign-in of its own.
    pub(crate) fn status(
        &self,
        server_id: &str,
        transport: &McpTransportConfig,
    ) -> Option<McpSignInStatus> {
        target_of(server_id, transport)?;
        let tokens = self.tokens(server_id);
        let mut state = held(&self.state);
        let server = state.entry(server_id.to_string()).or_default();
        let late = |attempt: &mut Attempt| attempt.started.elapsed() >= PAGE_LIFETIME;
        if server.attempt.take_if(late).is_some() {
            server.error = Some("The sign-in was not finished in time.".into());
        }
        let account = tokens
            .as_ref()
            .ok()
            .and_then(|tokens| tokens.authorization());
        let ended = tokens
            .as_ref()
            .is_ok_and(|tokens| held(&tokens.current).ended);
        Some(McpSignInStatus {
            account: account.map(|authorization| McpSignedIn {
                issuer: authorization.issuer,
                scopes: authorization.scopes,
            }),
            waiting: server.attempt.is_some(),
            error: server
                .error
                .clone()
                .or(tokens.as_ref().err().cloned())
                .or(ended.then(|| ENDED.into())),
            missing_scopes: tokens.map_or_else(|_| Vec::new(), |tokens| tokens.missing_scopes()),
        })
    }

    /// The tokens for a connection, or None when the server needs no sign-in.
    pub(crate) fn access_tokens(
        &self,
        server_id: &str,
        transport: &McpTransportConfig,
    ) -> Result<Option<Arc<dyn AccessTokens>>, String> {
        if target_of(server_id, transport).is_none() {
            return Ok(None);
        }
        Ok(Some(self.tokens(server_id)?))
    }

    /// The sign-in that ends when this server is deleted or changed.
    pub(crate) fn leaving(&self, server_id: &str) -> Option<Leaving> {
        let target = self.target(server_id).ok()?;
        let authorization = self.tokens(server_id).ok()?.authorization();
        Some(Leaving {
            target,
            authorization,
        })
    }

    /// The server is gone or another one now. Its provider is told without
    /// waiting for an answer.
    pub(crate) fn forget(&self, leaving: Leaving) {
        held(&self.state).remove(&leaving.target.server_id);
        if let Some(authorization) = leaving.authorization {
            std::thread::spawn(move || end(&leaving.target.url, &authorization));
        }
    }

    fn target(&self, server_id: &str) -> Result<Target, String> {
        let server = self
            .config()?
            .mcp_server(server_id)
            .ok_or_else(|| format!("unknown MCP server: {server_id}"))?;
        target_of(server_id, &server.transport)
            .ok_or_else(|| "This tool server is not set up for signing in.".into())
    }

    /// The one holder of a server's tokens, read from the store on first use.
    fn tokens(&self, server_id: &str) -> Result<Arc<ServerTokens>, String> {
        if let Some(tokens) = held(&self.state)
            .get(server_id)
            .and_then(|server| server.tokens.clone())
        {
            return Ok(tokens);
        }
        let target = self.target(server_id)?;
        let stored = self.config()?.mcp_sign_in(server_id)?;
        let authorization = stored
            .as_ref()
            .and_then(|stored| serde_json::from_str(stored).ok());
        let tokens = Arc::new(ServerTokens {
            target,
            config: self.config.clone(),
            turn: Mutex::default(),
            current: Mutex::new(Current {
                ended: stored.is_some() && authorization.is_none(),
                authorization,
                missing_scopes: Vec::new(),
            }),
        });
        // Another caller may have been faster. There must be only one.
        let mut state = held(&self.state);
        let server = state.entry(server_id.to_string()).or_default();
        Ok(server.tokens.get_or_insert(tokens).clone())
    }

    fn config(&self) -> Result<MutexGuard<'_, HostConfigService>, String> {
        self.config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())
    }
}

/// See [`McpSignIns::leaving`].
pub(crate) struct Leaving {
    target: Target,
    authorization: Option<Authorization>,
}

struct ServerTokens {
    target: Target,
    config: Arc<Mutex<HostConfigService>>,
    /// One change at a time: a renewal can use up the old refresh token.
    turn: Mutex<()>,
    /// Held for moments only, so that the status never waits for a request.
    current: Mutex<Current>,
}

struct Current {
    authorization: Option<Authorization>,
    /// The provider ended the sign-in, not the owner.
    ended: bool,
    missing_scopes: Vec<String>,
}

impl ServerTokens {
    fn authorization(&self) -> Option<Authorization> {
        held(&self.current).authorization.clone()
    }

    fn missing_scopes(&self) -> Vec<String> {
        held(&self.current).missing_scopes.clone()
    }

    fn target_is(&self, target: &Target) -> bool {
        self.target.transport == target.transport
    }

    /// Store a sign-in or its end. The caller holds `turn`.
    fn keep(&self, authorization: Option<Authorization>) -> Result<(), String> {
        let stored = authorization
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| format!("could not store the sign-in: {error}"))?;
        self.config
            .lock()
            .map_err(|_| "config lock poisoned".to_string())?
            .store_mcp_sign_in(&self.target.server_id, &self.target.transport, stored)?;
        *held(&self.current) = Current {
            authorization,
            ended: false,
            missing_scopes: Vec::new(),
        };
        Ok(())
    }
}

impl AccessTokens for ServerTokens {
    fn token(&self) -> Result<String, McpError> {
        let current = self.authorization().ok_or(McpError::SignInRequired)?;
        if current.ends_soon() && current.can_renew() {
            return self.renew(current.access_token());
        }
        Ok(current.access_token().into())
    }

    fn renew(&self, refused: &str) -> Result<String, McpError> {
        let _turn = held(&self.turn);
        let current = self.authorization().ok_or(McpError::SignInRequired)?;
        if current.access_token() != refused {
            return Ok(current.access_token().into());
        }
        let renewed = Http::new(&self.target.url, is_public_ip)
            .and_then(|http| oauth::refresh(&http, &current));
        match renewed {
            Ok(renewed) => {
                let token = renewed.access_token().to_string();
                let missing_scopes = self.missing_scopes();
                if let Err(error) = self.keep(Some(renewed.clone())) {
                    // The old one may be used up, so go on with the new one.
                    eprintln!("could not store a renewed tool server sign-in: {error}");
                    held(&self.current).authorization = Some(renewed);
                }
                held(&self.current).missing_scopes = missing_scopes;
                Ok(token)
            }
            Err(SignInError::Expired) => {
                if let Err(error) = self.keep(None) {
                    eprintln!("could not delete an ended tool server sign-in: {error}");
                    held(&self.current).authorization = None;
                }
                held(&self.current).ended = true;
                Err(McpError::SignInRequired)
            }
            Err(error) => Err(McpError::Transport(format!(
                "renewing the sign-in failed: {error}"
            ))),
        }
    }

    fn needs_scopes(&self, scopes: &[String]) {
        held(&self.current).missing_scopes = scopes.to_vec();
    }
}

fn target_of(server_id: &str, transport: &McpTransportConfig) -> Option<Target> {
    let McpTransportConfig::StreamableHttp {
        url,
        authentication: McpHttpAuthentication::OAuth { client_id },
    } = transport
    else {
        return None;
    };
    Some(Target {
        server_id: server_id.into(),
        transport: transport.clone(),
        url: url.clone(),
        client_id: client_id.clone(),
    })
}

/// Tell the provider that the access is over. Returns whether it confirmed.
fn end(url: &str, authorization: &Authorization) -> bool {
    Http::new(url, is_public_ip)
        .and_then(|http| oauth::revoke(&http, authorization))
        .unwrap_or(false)
}

/// As shown by itself in the interface.
fn sentence(error: &SignInError) -> String {
    let text = error.to_string();
    let mut characters = text.chars();
    let first = characters
        .next()
        .map(|first| first.to_uppercase().to_string());
    let end = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{}{}{end}", first.unwrap_or_default(), characters.as_str())
}

/// Every value here is replaced whole, so it is fine after a panic elsewhere.
fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
