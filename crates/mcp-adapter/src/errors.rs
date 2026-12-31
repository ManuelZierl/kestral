//! Adapter error shape. Every failure a server or transport can produce is
//! mapped into one of these variants; the bridge then contains them as
//! invocation failures — a misbehaving server can never crash the host.

use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    /// The wire is broken: process died, connection refused, malformed HTTP.
    #[error("MCP transport failure: {0}")]
    Transport(String),

    /// The endpoint refused a request at the HTTP level.
    #[error("MCP transport failure: MCP endpoint answered HTTP {0}")]
    HttpStatus(reqwest::StatusCode),

    /// The sign-in is missing, ended or was withdrawn. Only the owner can help.
    #[error("the sign-in to this tool server is no longer valid; sign in again under Settings → Tool servers")]
    SignInRequired,

    /// The sign-in is valid but does not cover this request.
    #[error("the sign-in to this tool server does not cover this ({}); sign in again under Settings → Tool servers to allow more", if .scopes.is_empty() { "the server did not say what is missing".to_string() } else { .scopes.join(", ") })]
    MoreAccessRequired { scopes: Vec<String> },

    /// The server answered, but not in the shape the protocol requires.
    #[error("MCP protocol violation: {0}")]
    Protocol(String),

    /// The server did not answer inside the budget.
    #[error("MCP '{method}' timed out after {timeout:?}")]
    Timeout { method: String, timeout: Duration },

    /// The caller cancelled the request (or its deadline passed).
    #[error("MCP request cancelled")]
    Cancelled,

    /// A JSON-RPC error object from the server.
    #[error("MCP server error {code}: {message}")]
    Server { code: i64, message: String },

    /// The tool itself reported failure (`isError: true` result).
    #[error("MCP tool failed: {0}")]
    Tool(String),

    /// A tool advertised a schema that is not valid JSON Schema. Caught
    /// before installation so a bad tool never enters the registry.
    #[error("MCP tool '{tool}' advertises an invalid {which} schema: {reason}")]
    InvalidToolSchema {
        tool: String,
        which: &'static str,
        reason: String,
    },
}
