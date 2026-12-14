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
    "image/apng",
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
        // The bytes are served unchanged, so keep the charset they were
        // uploaded with; only an absent or malformed one becomes UTF-8.
        let charset = declared
            .and_then(declared_charset)
            .unwrap_or("utf-8".to_string());
        return ServeAs {
            content_type: format!("text/plain; charset={charset}"),
            inline: true,
        };
    }
    ServeAs {
        content_type: "application/octet-stream".to_string(),
        inline: false,
    }
}

/// The `charset` parameter of a MIME type, if it is a plain token such as
/// `windows-1252` (no quotes, spaces or separators that could alter the header).
fn declared_charset(declared: &str) -> Option<String> {
    declared.split(';').skip(1).find_map(|param| {
        let (name, value) = param.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("charset") {
            return None;
        }
        let value = value.trim().trim_matches('"');
        let valid = !value.is_empty()
            && value.len() <= 40
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'));
        valid.then(|| value.to_ascii_lowercase())
    })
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
        for declared in ["image/png", "image/apng"] {
            let serve = serve_as(Some(declared));
            assert_eq!(serve.content_type, declared);
            assert!(serve.inline);
        }
    }

    #[test]
    fn text_keeps_a_valid_declared_charset() {
        let serve = serve_as(Some("text/plain; charset=windows-1252"));
        assert_eq!(serve.content_type, "text/plain; charset=windows-1252");
        let serve = serve_as(Some("text/html; Charset=\"ISO-8859-1\""));
        assert_eq!(serve.content_type, "text/plain; charset=iso-8859-1");
        for declared in [
            "text/plain",
            "text/plain; charset=",
            "text/plain; charset=utf-8, text/html",
            "text/plain; charset=a b",
        ] {
            assert_eq!(
                serve_as(Some(declared)).content_type,
                "text/plain; charset=utf-8",
                "{declared}"
            );
        }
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
