//! What the browser shows after the provider sent it back.

pub(crate) enum Page {
    SignedIn,
    Failed(String),
    /// Old, repeated or made up.
    Unknown,
}

pub(crate) const HEADERS: [(&str, &str); 5] = [
    ("Content-Type", "text/html; charset=utf-8"),
    ("Cache-Control", "no-store"),
    // The address holds the code.
    ("Referrer-Policy", "no-referrer"),
    ("X-Content-Type-Options", "nosniff"),
    (
        "Content-Security-Policy",
        "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'",
    ),
];

impl Page {
    pub(crate) fn status(&self) -> u16 {
        match self {
            Self::SignedIn => 200,
            Self::Failed(_) => 400,
            Self::Unknown => 404,
        }
    }
}

pub(crate) fn html(page: &Page) -> String {
    let (title, text) = match page {
        Page::SignedIn => (
            "You are signed in",
            "Close this window and go back to Kestral.",
        ),
        Page::Failed(reason) => ("The sign-in did not work", reason.as_str()),
        Page::Unknown => (
            "This sign-in is over",
            "Go back to Kestral and start it again under Settings → Tool servers.",
        ),
    };
    let text: String = text
        .chars()
        .map(|character| match character {
            '&' | '<' | '>' | '"' | '\'' => format!("&#{};", character as u32),
            other => other.to_string(),
        })
        .collect();
    format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title>\
         <style>:root{{color-scheme:light dark}}body{{font:1.1rem/1.5 system-ui,sans-serif;\
         max-width:32rem;margin:20vh auto;padding:0 1.5rem;overflow-wrap:anywhere}}</style>\
         <h1>{title}</h1><p>{text}</p></html>"
    )
}
