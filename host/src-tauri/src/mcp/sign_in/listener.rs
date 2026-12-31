//! Receives the browser on this computer (RFC 8252, section 7.3): a listener
//! on the loopback address that lives as long as one sign-in.
use std::time::Duration;

use mcp_adapter::oauth::{Callback, SignInError};
use tiny_http::{Header, Method, Response, Server};
use uuid::Uuid;

use super::{page, McpSignIns, Page};

/// Fixed, so that the owner can enter the address at a provider.
pub(super) const PORT: u16 = 41739;
const PATH: &str = "/callback";

pub(super) fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}{PATH}")
}

/// Another port is as good when the provider learns the address from us.
pub(super) fn bind(only_the_known_port: bool) -> Result<(Server, String), SignInError> {
    let ports: &[u16] = if only_the_known_port {
        &[PORT]
    } else {
        &[PORT, 0]
    };
    ports
        .iter()
        .find_map(|port| {
            let server = Server::http(("127.0.0.1", *port)).ok()?;
            let port = server.server_addr().to_ip()?.port();
            Some((server, address(port)))
        })
        .ok_or_else(|| {
            SignInError::Unreachable(format!(
                "Another program or sign-in uses port {PORT}, which the browser returns to. \
                 Finish or close it, then try again."
            ))
        })
}

pub(super) fn serve(server: &Server, sign_ins: &McpSignIns, attempt: Uuid) {
    while sign_ins.waits(attempt) {
        let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(250)) else {
            continue;
        };
        let (path, query) = request.url().split_once('?').unwrap_or((request.url(), ""));
        // Any page in the browser can call this address. Only the state of the
        // open sign-in ends the wait.
        let shown = if request.method() == &Method::Get && path == PATH {
            sign_ins.complete(Callback::from_query(query))
        } else {
            Page::Unknown
        };
        let mut response =
            Response::from_string(page::html(&shown)).with_status_code(shown.status());
        for (name, value) in page::HEADERS {
            response.add_header(
                Header::from_bytes(name, value).expect("the header is a valid constant"),
            );
        }
        let _ = request.respond(response);
    }
}
