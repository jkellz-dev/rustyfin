//! Debug log of every request (`RUST_LOG=rustyfin_server::request_log=debug`):
//! method, path, query, status and the client that asked (its MediaBrowser
//! `Client="..."`, else its User-Agent's first word), for finding what each
//! client asks for.
//! Query values that are credentials are replaced by `***`; headers and
//! bodies are never logged.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

/// Query keys whose values are credentials (compared case-insensitively).
const SECRET_KEYS: &[&str] = &[
    "api_key",
    "apikey",
    "x-emby-token",
    "x-mediabrowser-token",
    "token",
    "pw",
    "password",
];

/// `query` with every credential value replaced by `***`.
pub fn redact_query(query: &str) -> String {
    query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((key, _)) if SECRET_KEYS.iter().any(|s| key.eq_ignore_ascii_case(s)) => {
                format!("{key}=***")
            }
            _ => pair.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// The client a request names: `Client="Finamp"` in its `Authorization` or
/// `X-Emby-Authorization` header, else the first word of its User-Agent.
pub fn client_name(headers: &axum::http::HeaderMap) -> String {
    for name in ["authorization", "x-emby-authorization"] {
        if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok())
            && let Some(start) = value.find("Client=\"")
        {
            let rest = &value[start + 8..];
            if let Some(end) = rest.find('"') {
                return rest[..end].to_string();
            }
        }
    }
    headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .and_then(|ua| ua.split(['/', ' ']).next())
        .filter(|s| !s.is_empty())
        .unwrap_or("-")
        .to_string()
}

/// Logs each request at debug level once it is answered.
pub async fn log_request(req: Request, next: Next) -> Response {
    if !tracing::enabled!(target: "rustyfin_server::request_log", tracing::Level::DEBUG) {
        return next.run(req).await;
    }
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(redact_query).unwrap_or_default();
    let client = client_name(req.headers());
    let started = std::time::Instant::now();
    let response = next.run(req).await;
    tracing::debug!(
        target: "rustyfin_server::request_log",
        "{method} {path}{}{query} -> {} in {:?} [{client}]",
        if query.is_empty() { "" } else { "?" },
        response.status().as_u16(),
        started.elapsed()
    );
    response
}

#[cfg(test)]
mod tests {
    use super::client_name;
    use axum::http::HeaderMap;

    #[test]
    fn the_client_is_named_by_its_header_else_its_user_agent() {
        let mut h = HeaderMap::new();
        h.insert(
            "authorization",
            r#"MediaBrowser Client="Finamp", Device="iPhone", DeviceId="x", Version="0.9""#
                .parse()
                .unwrap(),
        );
        assert_eq!(client_name(&h), "Finamp");
        let mut h = HeaderMap::new();
        h.insert("user-agent", "Plezy/1.4 (iOS)".parse().unwrap());
        assert_eq!(client_name(&h), "Plezy");
        assert_eq!(client_name(&HeaderMap::new()), "-");
    }
}
