//! Response headers for files whose bytes come from users or agents
//! (chat attachments, uploaded images).
//!
//! These files are served from the app's own origin. If a browser rendered one
//! as HTML or SVG with scripts, that script would run with full access to the
//! local API, so script-capable types are downgraded and every response is
//! sandboxed.

use axum::http::{HeaderValue, header, response::Builder};

/// Sandboxed, script-free policy for anything served from user content.
pub(crate) const UNTRUSTED_FILE_CSP: &str =
    "sandbox; default-src 'none'; img-src data:; style-src 'unsafe-inline'";

/// Raster image types a browser can only ever draw, never execute.
const INLINE_IMAGE_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/bmp",
    "image/x-icon",
    "image/vnd.microsoft.icon",
    "image/tiff",
    "image/heic",
    "image/heif",
    // SVG can carry script, but the sandbox CSP below keeps it inert, and
    // `<img>` never runs SVG script in the first place.
    "image/svg+xml",
];

/// How an untrusted file should be served.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ServeAs {
    pub content_type: String,
    pub inline: bool,
}

/// Decide the Content-Type and disposition for a declared MIME type.
///
/// - Known image types keep their type and display inline.
/// - Any `text/*` (including `text/html`, `text/javascript`, `text/xml`) is
///   served as `text/plain`, so it is shown as source instead of executed.
/// - Everything else is a download.
pub(crate) fn serve_as(declared: Option<&str>) -> ServeAs {
    let essence = declared
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();

    if INLINE_IMAGE_TYPES.contains(&essence.as_str()) {
        return ServeAs {
            content_type: essence,
            inline: true,
        };
    }
    if essence.starts_with("text/") {
        return ServeAs {
            content_type: "text/plain; charset=utf-8".to_string(),
            inline: true,
        };
    }
    ServeAs {
        content_type: "application/octet-stream".to_string(),
        inline: false,
    }
}

/// Add Content-Type, nosniff and the sandbox CSP to a response builder.
pub(crate) fn apply(builder: Builder, serve: &ServeAs) -> Builder {
    builder
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_str(&serve.content_type)
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CONTENT_SECURITY_POLICY, UNTRUSTED_FILE_CSP)
}

/// `Content-Disposition` value; `filename` must already be sanitized.
pub(crate) fn disposition(serve: &ServeAs, filename: &str) -> String {
    let kind = if serve.inline { "inline" } else { "attachment" };
    format!("{kind}; filename=\"{filename}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_capable_text_is_served_as_plain_text() {
        for declared in [
            "text/html",
            "TEXT/HTML; charset=utf-8",
            "text/javascript",
            "text/xml",
        ] {
            let serve = serve_as(Some(declared));
            assert_eq!(
                serve.content_type, "text/plain; charset=utf-8",
                "{declared}"
            );
            assert!(serve.inline);
        }
    }

    #[test]
    fn images_stay_inline() {
        let serve = serve_as(Some("image/png"));
        assert_eq!(serve.content_type, "image/png");
        assert!(serve.inline);
    }

    #[test]
    fn unknown_and_xml_application_types_download() {
        for declared in [
            Some("application/xhtml+xml"),
            Some("application/javascript"),
            Some("application/pdf"),
            None,
        ] {
            let serve = serve_as(declared);
            assert_eq!(
                serve.content_type, "application/octet-stream",
                "{declared:?}"
            );
            assert!(!serve.inline);
            assert!(disposition(&serve, "a.bin").starts_with("attachment;"));
        }
    }
}
