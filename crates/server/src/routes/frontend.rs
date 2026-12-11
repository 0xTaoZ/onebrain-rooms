use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue},
    response::{IntoResponse, Response},
};
use reqwest::{StatusCode, header};
use rust_embed::RustEmbed;

/// Page policy for the app shell. Scripts only load from this origin (no inline
/// or injected script), so an XSS cannot reach the local API or the desktop
/// bridge. Styles allow inline because React and the motion libraries set style
/// attributes; Inter and JetBrains Mono come from Google Fonts.
const APP_CSP_BEFORE_CONNECT: &str = "default-src 'self'; \
script-src 'self'; \
style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; \
font-src 'self' data: https://fonts.gstatic.com; \
img-src 'self' data: blob: https:; \
media-src 'self' data: blob:; ";
const APP_CSP_AFTER_CONNECT: &str = "; worker-src 'self' blob:; \
object-src 'none'; \
base-uri 'self'; \
form-action 'self'; \
frame-ancestors 'none'";

/// Build the page CSP. `connect-src` names this page's own host for `ws:` and
/// `wss:` explicitly: older WebKit does not let `'self'` cover WebSocket URLs,
/// which would break the chat stream over LAN/Tailscale (`https://<ip>:<port>`).
fn app_csp(headers: &HeaderMap) -> String {
    let mut connect = String::from("connect-src 'self' ws://127.0.0.1:* ws://localhost:*");
    if let Some(host) = page_host(headers) {
        connect.push_str(&format!(" ws://{host} wss://{host}"));
    }
    format!("{APP_CSP_BEFORE_CONNECT}{connect}{APP_CSP_AFTER_CONNECT}")
}

/// The request's Host as `host[:port]`, only if it is a plain hostname, IPv4 or
/// bracketed IPv6 authority, so it cannot inject extra CSP directives.
fn page_host(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::HOST)?.to_str().ok()?.trim();
    let authority = raw.parse::<axum::http::uri::Authority>().ok()?;
    let host = authority.host();
    let valid = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
    if !valid {
        return None;
    }
    Some(match authority.port_u16() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

fn html_response(body: Vec<u8>, csp: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, HeaderValue::from_static("text/html"))
        .header(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_str(csp)
                .unwrap_or_else(|_| HeaderValue::from_static("default-src 'self'")),
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(body))
        .unwrap()
}

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
pub struct Assets;

pub async fn serve_frontend(
    uri: axum::extract::Path<String>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let path = uri.trim_start_matches('/');
    serve_file(path, &headers).await
}

pub async fn serve_frontend_root(headers: HeaderMap) -> impl IntoResponse {
    serve_file("index.html", &headers).await
}

async fn serve_file(path: &str, headers: &HeaderMap) -> impl IntoResponse + use<> {
    let file = Assets::get(path);

    match file {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            if mime.essence_str() == "text/html" {
                return html_response(content.data.into_owned(), &app_csp(headers));
            }

            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    HeaderValue::from_str(mime.as_ref()).unwrap(),
                )
                .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
                .body(Body::from(content.data.into_owned()))
                .unwrap()
        }
        None => {
            // For SPA routing, serve index.html for unknown routes
            if let Some(index) = Assets::get("index.html") {
                html_response(index.data.into_owned(), &app_csp(headers))
            } else {
                Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::from("404 Not Found"))
                    .unwrap()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers_with_host(host: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_str(host).unwrap());
        headers
    }

    #[test]
    fn csp_names_lan_host_for_websockets() {
        let csp = app_csp(&headers_with_host("192.168.1.2:4433"));
        assert!(csp.contains("connect-src 'self' ws://127.0.0.1:* ws://localhost:* ws://192.168.1.2:4433 wss://192.168.1.2:4433;"));
        assert!(csp.contains("script-src 'self';"));
        assert!(csp.ends_with("frame-ancestors 'none'"));
    }

    #[test]
    fn csp_ignores_hosts_that_could_inject_directives() {
        for host in ["evil.example;script-src *", "a b", ""] {
            let mut headers = HeaderMap::new();
            if let Ok(value) = HeaderValue::from_str(host) {
                headers.insert(header::HOST, value);
            }
            let csp = app_csp(&headers);
            assert!(
                csp.contains("connect-src 'self' ws://127.0.0.1:* ws://localhost:*;"),
                "{host}"
            );
            assert!(!csp.contains("script-src *"), "{host}");
        }
    }
}
