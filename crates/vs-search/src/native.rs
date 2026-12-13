//! `native_post`: the app uploads the image itself over HTTPS (spike S2:
//! Yandex answers JSON with `cbir_id` in ~1.6 s; the result URL needs no cookies).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::time::Duration;

use vs_core::engines::NativeResponse as ResponseKind;
use vs_core::handoff::NativePostRequest;

use crate::{SearchError, SearchResult};

/// Maximum response body read from an engine endpoint (4 MiB).
const MAX_BODY_BYTES: u64 = 4 << 20;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

/// Something that can perform a [`NativePostRequest`] and return the raw
/// response. A trait so the planner is testable without network access.
pub trait NativePoster: Send + Sync {
    fn post(&self, request: &NativePostRequest, image_bytes: &[u8])
    -> SearchResult<NativeResponse>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeResponse {
    pub status: u16,
    /// `Location` header for redirects.
    pub location: Option<String>,
    pub body: String,
}

/// HTTPS client (ureq, rustls) with a desktop User-Agent and a short timeout.
#[derive(Debug, Default)]
pub struct HttpPoster {
    _private: (),
}

impl HttpPoster {
    pub fn new() -> Self {
        Self::default()
    }
}

fn random_boundary() -> SearchResult<String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw)
        .map_err(|e| SearchError::Network(format!("multipart boundary: {e}")))?;
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("----vs{hex}"))
}

fn sanitize_quoted(value: &str) -> String {
    value
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '\0'))
        .map(|c| if c == '"' { '_' } else { c })
        .collect()
}

/// Builds an RFC 7578 `multipart/form-data` payload and its `Content-Type` value.
pub(crate) fn build_multipart(
    fields: &BTreeMap<String, String>,
    file_field: &str,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> SearchResult<(String, Vec<u8>)> {
    let boundary = random_boundary()?;
    let mut body = Vec::with_capacity(bytes.len() + 512);
    for (k, v) in fields {
        let name = sanitize_quoted(k);
        let _ = write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{v}\r\n"
        );
    }
    let field = sanitize_quoted(file_field);
    let fname = sanitize_quoted(filename);
    let safe_mime = sanitize_quoted(mime);
    let _ = write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{fname}\"\r\nContent-Type: {safe_mime}\r\n\r\n"
    );
    body.extend_from_slice(bytes);
    let _ = write!(body, "\r\n--{boundary}--\r\n");
    Ok((format!("multipart/form-data; boundary={boundary}"), body))
}

impl NativePoster for HttpPoster {
    fn post(
        &self,
        request: &NativePostRequest,
        image_bytes: &[u8],
    ) -> SearchResult<NativeResponse> {
        let (content_type, body) = build_multipart(
            &request.fields,
            &request.file_field,
            &request.filename,
            &request.mime,
            image_bytes,
        )?;
        let follow = !matches!(request.response, ResponseKind::RedirectLocation);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(if follow { 5 } else { 0 })
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .into();

        let mut call = agent
            .post(&request.url)
            .header("Content-Type", &content_type)
            .header("User-Agent", USER_AGENT);
        for (k, v) in &request.headers {
            call = call.header(k, v);
        }

        let mut resp = call
            .send(&body[..])
            .map_err(|e| SearchError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let location = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut raw = Vec::new();
        resp.body_mut()
            .as_reader()
            .take(MAX_BODY_BYTES)
            .read_to_end(&mut raw)
            .map_err(|e| SearchError::Network(format!("read body: {e}")))?;

        Ok(NativeResponse {
            status,
            location,
            body: String::from_utf8_lossy(&raw).into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::{Ipv4Addr, TcpListener};
    use std::thread;

    use super::*;

    #[test]
    fn multipart_contains_fields_and_binary_payload() {
        let mut fields = BTreeMap::new();
        fields.insert("prg".into(), "1".into());
        let (ct, body) = build_multipart(
            &fields,
            "upfile",
            "shot\".jpg",
            "image/jpeg",
            b"\xFF\xD8\xFF",
        )
        .unwrap();
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains(&format!("--{boundary}\r\n")));
        assert!(text.contains("name=\"prg\"\r\n\r\n1\r\n"));
        assert!(text.contains("name=\"upfile\"; filename=\"shot_.jpg\""));
        assert!(text.contains("Content-Type: image/jpeg\r\n\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
        assert!(body.windows(3).any(|w| w == b"\xFF\xD8\xFF"));
    }

    #[test]
    fn http_poster_posts_to_loopback_and_parses_response() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut content_len = 0usize;
            let mut saw_custom_header = false;
            let mut line = String::new();
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(rest) = lower.strip_prefix("content-length:") {
                    content_len = rest.trim().parse().unwrap();
                }
                if lower.starts_with("x-test:") && line.contains("ok") {
                    saw_custom_header = true;
                }
            }
            let mut body = vec![0u8; content_len];
            reader.read_exact(&mut body).unwrap();
            assert!(request_line.starts_with("POST /upload "));
            assert!(saw_custom_header);
            assert!(body.windows(4).any(|w| w == b"IMG!"));

            let json = r#"{"ok":true}"#;
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nLocation: https://example.com/res\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                json.len(),
                json
            );
            stream.write_all(reply.as_bytes()).unwrap();
        });

        let req = NativePostRequest {
            url: format!("http://127.0.0.1:{port}/upload"),
            file_field: "upfile".into(),
            fields: BTreeMap::from([("k".into(), "v".into())]),
            headers: BTreeMap::from([("X-Test".into(), "ok".into())]),
            filename: "crop.jpg".into(),
            mime: "image/jpeg".into(),
            response: ResponseKind::RedirectLocation,
        };
        let resp = HttpPoster::new().post(&req, b"IMG!").unwrap();
        server.join().unwrap();

        assert_eq!(resp.status, 200);
        assert_eq!(resp.location.as_deref(), Some("https://example.com/res"));
        assert_eq!(resp.body, r#"{"ok":true}"#);
    }
}
