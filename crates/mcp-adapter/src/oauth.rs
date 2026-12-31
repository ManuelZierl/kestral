//! Signing in to an MCP server: the client side of the MCP authorization
//! specification (revision 2025-11-25) for HTTP servers.
//!
//! The server names its authorization server through protected resource
//! metadata (RFC 9728). Its endpoints come from RFC 8414 or OpenID Connect
//! metadata. The client is entered by the owner or registered (RFC 7591), and
//! the sign-in is an authorization code flow with PKCE, bound to this one
//! server by a resource indicator (RFC 8707).
//!
//! Everything a server says here is untrusted. Each address must be HTTPS, a
//! public server cannot send requests into the private network, redirects are
//! not followed, and answers are bounded. This module keeps nothing: the host
//! stores the `Authorization` with its other credentials.

mod http;
#[cfg(test)]
mod tests;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oauth2::basic::{BasicClient, BasicErrorResponseType, BasicTokenResponse};
use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, RefreshToken, RequestTokenError, Scope, TokenResponse, TokenUrl,
};
use reqwest::header::{HeaderMap, WWW_AUTHENTICATE};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub use self::http::{is_loopback, Http, IsPublic};
use crate::errors::McpError;

/// A token this close to its end is renewed before it is used.
const RENEW_BEFORE: Duration = Duration::from_secs(60);
const MAX_SCOPES: usize = 100;
/// What a server says about an error is shown up to here.
const MAX_ERROR_CHARS: usize = 200;

/// Gives the HTTP transport its access token for one server.
pub trait AccessTokens: Send + Sync {
    /// A token that should be accepted now.
    fn token(&self) -> Result<String, McpError>;
    /// The server refused `refused`. Returns a newer one.
    fn renew(&self, refused: &str) -> Result<String, McpError>;
    /// A tool needs more access than the sign-in gave.
    fn needs_scopes(&self, scopes: &[String]);
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    /// The owner said no, or the server did.
    #[error("the sign-in was refused: {0}")]
    Refused(String),
    /// Nothing but a new sign-in helps.
    #[error("the sign-in is no longer valid")]
    Expired,
    /// This server asks for something this client does not do.
    #[error("{0}")]
    Unsupported(String),
    /// Metadata or an answer that contradicts the address it came from.
    #[error("the server's sign-in details are not trustworthy: {0}")]
    Untrusted(String),
    #[error("{0}")]
    Unreachable(String),
}

/// What a server said when it refused a request for lack of a sign-in.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub resource_metadata: Option<String>,
    pub scopes: Vec<String>,
    pub error: Option<String>,
}

impl Challenge {
    /// The Bearer challenge among `WWW-Authenticate` headers.
    pub fn from_headers(headers: &HeaderMap) -> Option<Self> {
        headers
            .get_all(WWW_AUTHENTICATE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| http_auth::parse_challenges(value).ok())
            .flatten()
            .find(|challenge| challenge.scheme.eq_ignore_ascii_case("bearer"))
            .map(|challenge| {
                let parameter = |name: &str| {
                    challenge
                        .params
                        .iter()
                        .find(|(key, _)| key.eq_ignore_ascii_case(name))
                        .map(|(_, value)| value.to_unescaped())
                };
                Self {
                    resource_metadata: parameter("resource_metadata"),
                    scopes: scopes_of(&parameter("scope").unwrap_or_default()),
                    error: parameter("error"),
                }
            })
    }
}

#[derive(Deserialize)]
struct ResourceMetadata {
    resource: String,
    #[serde(default)]
    authorization_servers: Vec<String>,
    scopes_supported: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
struct ServerMetadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    revocation_endpoint: Option<String>,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
}

/// Where and for what to sign in, checked.
#[derive(Debug, Clone)]
pub struct Discovery {
    /// What the token will be valid for.
    pub resource: String,
    pub scopes: Vec<String>,
    metadata: ServerMetadata,
}

impl Discovery {
    /// Who asks for the sign-in.
    pub fn issuer(&self) -> &str {
        &self.metadata.issuer
    }

    pub fn can_register(&self) -> bool {
        self.metadata.registration_endpoint.is_some()
    }
}

/// How this client proves who it is at the token endpoint.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ClientAuth {
    None,
    Basic,
    Post,
}

/// This host as the authorization server knows it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    id: String,
    secret: Option<String>,
    auth: ClientAuth,
    redirect_uri: String,
}

impl Client {
    /// A client the owner registered with the provider beforehand.
    pub fn entered(
        discovery: &Discovery,
        id: String,
        secret: Option<String>,
        redirect_uri: String,
    ) -> Self {
        let post_only = discovery
            .metadata
            .token_endpoint_auth_methods_supported
            .as_ref()
            .is_some_and(|methods| !methods.iter().any(|method| method == "client_secret_basic"));
        let auth = match (&secret, post_only) {
            (None, _) => ClientAuth::None,
            (Some(_), false) => ClientAuth::Basic,
            (Some(_), true) => ClientAuth::Post,
        };
        Self {
            id,
            secret,
            auth,
            redirect_uri,
        }
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }
}

/// A finished sign-in. Holds secrets, so it has no `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authorization {
    pub resource: String,
    pub issuer: String,
    pub scopes: Vec<String>,
    /// Seconds since 1970. None when the server did not say.
    pub expires_at: Option<u64>,
    token_endpoint: String,
    revocation_endpoint: Option<String>,
    client: Client,
    access_token: String,
    refresh_token: Option<String>,
}

impl Authorization {
    pub fn access_token(&self) -> &str {
        &self.access_token
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn can_renew(&self) -> bool {
        self.refresh_token.is_some()
    }

    pub fn ends_soon(&self) -> bool {
        self.expires_at
            .is_some_and(|end| end <= now() + RENEW_BEFORE.as_secs())
    }
}

/// A sign-in the owner has not finished in the browser yet.
pub struct PendingSignIn {
    /// The page to open.
    pub url: String,
    /// Names this sign-in in the answer.
    pub state: String,
    discovery: Discovery,
    client: Client,
    scopes: Vec<String>,
    verifier: PkceCodeVerifier,
}

/// The query of the address the browser was sent back to. Holds a code, so it
/// has no `Debug`.
#[derive(Default)]
pub struct Callback {
    pub state: String,
    code: Option<String>,
    iss: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

impl Callback {
    pub fn from_query(query: &str) -> Self {
        let mut callback = Self::default();
        for (name, value) in oauth2::url::form_urlencoded::parse(query.as_bytes()) {
            let value = value.into_owned();
            match name.as_ref() {
                "state" => callback.state = value,
                "code" => callback.code = Some(value),
                "iss" => callback.iss = Some(value),
                "error" => callback.error = Some(value),
                "error_description" => callback.error_description = Some(value),
                _ => {}
            }
        }
        callback
    }
}

/// Ask the server how to sign in, and check that the answers fit together.
pub fn discover(http: &Http) -> Result<Discovery, SignInError> {
    let challenge = http.challenge()?;
    let endpoint = http.endpoint();
    let addresses = match &challenge.resource_metadata {
        Some(address) => vec![http.checked(address)?],
        None => well_known(endpoint, "oauth-protected-resource"),
    };
    let mut resource = None;
    for address in addresses {
        if let Some(found) = http.get_json::<ResourceMetadata>(address)? {
            resource = Some(found);
            break;
        }
    }
    let resource = resource.ok_or_else(|| {
        SignInError::Unsupported(
            "The server does not say where to sign in. It may need a token instead.".into(),
        )
    })?;
    if !covers(&resource.resource, endpoint) {
        return Err(SignInError::Untrusted(format!(
            "they are for {}, not for {endpoint}",
            shown(&resource.resource)
        )));
    }
    let issuer = resource
        .authorization_servers
        .first()
        .ok_or_else(|| SignInError::Unsupported("The server names no place to sign in.".into()))?;
    let issuer_url = http.checked(issuer)?;
    let mut metadata = None;
    for address in issuer_metadata(&issuer_url) {
        if let Some(found) = http.get_json::<ServerMetadata>(address)? {
            metadata = Some(found);
            break;
        }
    }
    let metadata = metadata.ok_or_else(|| {
        SignInError::Unsupported(format!(
            "{} does not describe how to sign in.",
            shown(issuer)
        ))
    })?;
    if metadata.issuer.trim_end_matches('/') != issuer.trim_end_matches('/') {
        return Err(SignInError::Untrusted(format!(
            "{} calls itself {}",
            shown(issuer),
            shown(&metadata.issuer)
        )));
    }
    for address in [&metadata.authorization_endpoint, &metadata.token_endpoint]
        .into_iter()
        .chain(&metadata.registration_endpoint)
        .chain(&metadata.revocation_endpoint)
    {
        http.checked(address)?;
    }
    if !metadata
        .code_challenge_methods_supported
        .iter()
        .any(|method| method == "S256")
    {
        return Err(SignInError::Unsupported(format!(
            "{} does not support the protection (PKCE) that this sign-in needs.",
            shown(issuer)
        )));
    }
    let mut scopes = if challenge.scopes.is_empty() {
        resource.scopes_supported.unwrap_or_default()
    } else {
        challenge.scopes
    };
    scopes.retain(|scope| is_scope(scope));
    scopes.truncate(MAX_SCOPES);
    Ok(Discovery {
        resource: resource.resource,
        scopes,
        metadata,
    })
}

/// Introduce this host to the authorization server (RFC 7591).
pub fn register(
    http: &Http,
    discovery: &Discovery,
    redirect_uri: &str,
) -> Result<Client, SignInError> {
    #[derive(Deserialize)]
    struct Registered {
        client_id: String,
        client_secret: Option<String>,
        token_endpoint_auth_method: Option<String>,
    }

    let metadata = &discovery.metadata;
    let address = metadata.registration_endpoint.as_ref().ok_or_else(|| {
        SignInError::Unsupported(format!(
            "{} does not accept new programs by itself. Register Kestral there and enter the client ID it gives you.",
            shown(&metadata.issuer)
        ))
    })?;
    let supported = |method: &str| {
        metadata
            .token_endpoint_auth_methods_supported
            .as_ref()
            .is_some_and(|methods| methods.iter().any(|known| known == method))
    };
    // Without a list, the standard says that only Basic is certain.
    let method = ["none", "client_secret_post"]
        .into_iter()
        .find(|method| supported(method))
        .unwrap_or("client_secret_basic");
    let loopback = Url::parse(redirect_uri).is_ok_and(|url| is_loopback(&url));
    let registered: Registered = http.post_json(
        http.checked(address)?,
        &json!({
            "client_name": "Kestral",
            "application_type": if loopback { "native" } else { "web" },
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": method,
        }),
    )?;
    let auth = match registered
        .token_endpoint_auth_method
        .as_deref()
        .unwrap_or(method)
    {
        _ if registered.client_secret.is_none() => ClientAuth::None,
        "client_secret_post" => ClientAuth::Post,
        "client_secret_basic" => ClientAuth::Basic,
        "none" => ClientAuth::None,
        other => {
            return Err(SignInError::Unsupported(format!(
                "The server asks for an unsupported client authentication: {}.",
                shown(other)
            )))
        }
    };
    Ok(Client {
        id: registered.client_id,
        secret: registered.client_secret,
        auth,
        redirect_uri: redirect_uri.into(),
    })
}

/// Build the page address. Nothing is sent yet.
pub fn begin(
    discovery: Discovery,
    client: Client,
    scopes: Vec<String>,
) -> Result<PendingSignIn, SignInError> {
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let redirect = redirect_url(&client)?;
    let (url, state) = basic_client(&client)
        .set_auth_uri(
            AuthUrl::new(discovery.metadata.authorization_endpoint.clone()).map_err(malformed)?,
        )
        .set_redirect_uri(redirect)
        .authorize_url(CsrfToken::new_random)
        .set_pkce_challenge(challenge)
        .add_scopes(scopes.iter().cloned().map(Scope::new))
        .add_extra_param("resource", discovery.resource.clone())
        .url();
    Ok(PendingSignIn {
        url: url.into(),
        state: state.into_secret(),
        discovery,
        client,
        scopes,
        verifier,
    })
}

impl PendingSignIn {
    /// What the access is for.
    pub fn resource(&self) -> &str {
        &self.discovery.resource
    }

    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }

    /// Trade the answer of the browser for tokens.
    pub fn finish(self, http: &Http, callback: Callback) -> Result<Authorization, SignInError> {
        if callback.state != self.state {
            return Err(SignInError::Untrusted(
                "the answer belongs to another sign-in".into(),
            ));
        }
        let metadata = &self.discovery.metadata;
        // RFC 9207: an answer of another authorization server is not ours.
        let from_issuer = match &callback.iss {
            Some(issuer) => issuer == &metadata.issuer,
            None => !metadata.authorization_response_iss_parameter_supported,
        };
        if !from_issuer {
            return Err(SignInError::Untrusted(format!(
                "the answer does not come from {}",
                shown(&metadata.issuer)
            )));
        }
        if let Some(error) = callback.error {
            return Err(SignInError::Refused(shown(
                &callback.error_description.unwrap_or(error),
            )));
        }
        let code = callback
            .code
            .ok_or_else(|| SignInError::Untrusted("the answer holds no code".into()))?;
        let response = basic_client(&self.client)
            .set_token_uri(TokenUrl::new(metadata.token_endpoint.clone()).map_err(malformed)?)
            .set_redirect_uri(redirect_url(&self.client)?)
            .exchange_code(AuthorizationCode::new(code))
            .set_pkce_verifier(self.verifier)
            .add_extra_param("resource", self.discovery.resource.clone())
            .request(&|request| http.send_oauth(request))
            .map_err(token_error)?;
        let authorization = Authorization {
            resource: self.discovery.resource,
            issuer: metadata.issuer.clone(),
            scopes: self.scopes,
            expires_at: None,
            token_endpoint: metadata.token_endpoint.clone(),
            revocation_endpoint: metadata.revocation_endpoint.clone(),
            client: self.client,
            access_token: String::new(),
            refresh_token: None,
        };
        with_tokens(authorization, &response)
    }
}

/// Get a new access token without the owner.
pub fn refresh(http: &Http, current: &Authorization) -> Result<Authorization, SignInError> {
    let refresh_token = current.refresh_token.clone().ok_or(SignInError::Expired)?;
    http.checked(&current.token_endpoint)?;
    let response = basic_client(&current.client)
        .set_token_uri(TokenUrl::new(current.token_endpoint.clone()).map_err(malformed)?)
        .exchange_refresh_token(&RefreshToken::new(refresh_token))
        .add_extra_param("resource", current.resource.clone())
        .request(&|request| http.send_oauth(request))
        .map_err(|error| match token_error(error) {
            SignInError::Refused(_) => SignInError::Expired,
            other => other,
        })?;
    with_tokens(current.clone(), &response)
}

/// Tell the authorization server to forget the tokens (RFC 7009). Returns
/// false when it offers no way to do so.
pub fn revoke(http: &Http, current: &Authorization) -> Result<bool, SignInError> {
    let Some(address) = &current.revocation_endpoint else {
        return Ok(false);
    };
    let address = http.checked(address)?;
    // The refresh token first: it could otherwise get another access token.
    let tokens = current
        .refresh_token
        .iter()
        .map(|token| (token, "refresh_token"))
        .chain([(&current.access_token, "access_token")]);
    let mut result = Ok(true);
    for (token, kind) in tokens {
        // Try both, whatever happens to the first.
        if let Err(error) = http.revoke(&address, &current.client, token, kind) {
            result = Err(error);
        }
    }
    result
}

fn with_tokens(
    mut authorization: Authorization,
    response: &BasicTokenResponse,
) -> Result<Authorization, SignInError> {
    if !matches!(response.token_type(), oauth2::basic::BasicTokenType::Bearer) {
        return Err(SignInError::Unsupported(
            "The server gave a kind of token that Kestral cannot use.".into(),
        ));
    }
    authorization.access_token = response.access_token().secret().clone();
    // It is sent as a header, so refuse now what could not be sent then.
    if authorization.access_token.is_empty()
        || !authorization
            .access_token
            .bytes()
            .all(|byte| byte.is_ascii_graphic())
    {
        return Err(SignInError::Untrusted("the token is malformed".into()));
    }
    authorization.expires_at = response
        .expires_in()
        .map(|seconds| now().saturating_add(seconds.as_secs()));
    // Without a new one, the old one stays valid.
    if let Some(token) = response.refresh_token() {
        authorization.refresh_token = Some(token.secret().clone());
    }
    if let Some(scopes) = response.scopes() {
        authorization.scopes = scopes
            .iter()
            .map(|scope| scope.to_string())
            .filter(|scope| is_scope(scope))
            .take(MAX_SCOPES)
            .collect();
    }
    Ok(authorization)
}

fn basic_client(client: &Client) -> BasicClient {
    let mut basic = BasicClient::new(ClientId::new(client.id.clone()));
    if let (Some(secret), true) = (&client.secret, client.auth != ClientAuth::None) {
        basic = basic.set_client_secret(ClientSecret::new(secret.clone()));
    }
    basic.set_auth_type(match client.auth {
        ClientAuth::Basic => AuthType::BasicAuth,
        ClientAuth::None | ClientAuth::Post => AuthType::RequestBody,
    })
}

fn redirect_url(client: &Client) -> Result<RedirectUrl, SignInError> {
    RedirectUrl::new(client.redirect_uri.clone()).map_err(malformed)
}

fn malformed(_: oauth2::url::ParseError) -> SignInError {
    SignInError::Untrusted("an address is malformed".into())
}

/// The library's errors can quote a whole answer, so only known parts are used.
fn token_error(
    error: RequestTokenError<SignInError, oauth2::basic::BasicErrorResponse>,
) -> SignInError {
    match error {
        RequestTokenError::ServerResponse(response) => match response.error() {
            BasicErrorResponseType::InvalidGrant
            | BasicErrorResponseType::InvalidClient
            | BasicErrorResponseType::UnauthorizedClient => {
                SignInError::Refused(shown(match response.error_description() {
                    Some(description) => description,
                    None => response.error().as_ref(),
                }))
            }
            error => SignInError::Unreachable(format!(
                "The server could not complete the sign-in ({}).",
                shown(error.as_ref())
            )),
        },
        RequestTokenError::Request(error) => error,
        RequestTokenError::Parse(..) | RequestTokenError::Other(_) => {
            SignInError::Unreachable("The server's answer to the sign-in was unusable.".into())
        }
    }
}

/// Whether metadata for `resource` speaks for `endpoint`: the same origin, and
/// its path or one above it.
fn covers(resource: &str, endpoint: &Url) -> bool {
    let Ok(resource) = Url::parse(resource) else {
        return false;
    };
    let path = resource.path().trim_end_matches('/');
    resource.origin() == endpoint.origin()
        && resource.fragment().is_none()
        && resource.query().is_none()
        && endpoint
            .path()
            .strip_prefix(path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The well-known addresses for a URL: for its path, then for the origin.
fn well_known(url: &Url, name: &str) -> Vec<Url> {
    let path = url.path().trim_end_matches('/');
    let mut addresses = vec![with_path(url, &format!("/.well-known/{name}{path}"))];
    if !path.is_empty() {
        addresses.push(with_path(url, &format!("/.well-known/{name}")));
    }
    addresses
}

/// In the order the specification sets.
fn issuer_metadata(issuer: &Url) -> Vec<Url> {
    let path = issuer.path().trim_end_matches('/');
    let mut addresses = vec![
        with_path(
            issuer,
            &format!("/.well-known/oauth-authorization-server{path}"),
        ),
        with_path(issuer, &format!("/.well-known/openid-configuration{path}")),
    ];
    if !path.is_empty() {
        addresses.push(with_path(
            issuer,
            &format!("{path}/.well-known/openid-configuration"),
        ));
    }
    addresses
}

fn with_path(url: &Url, path: &str) -> Url {
    let mut url = url.clone();
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    url
}

fn scopes_of(text: &str) -> Vec<String> {
    text.split_ascii_whitespace()
        .filter(|scope| is_scope(scope))
        .take(MAX_SCOPES)
        .map(Into::into)
        .collect()
}

/// RFC 6749, section 3.3.
fn is_scope(scope: &str) -> bool {
    !scope.is_empty()
        && scope.len() <= 256
        && scope
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'"' && byte != b'\\')
}

/// Text of a server, safe to show.
fn shown(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(MAX_ERROR_CHARS)
        .collect()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}
