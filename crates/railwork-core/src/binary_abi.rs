//! Zero-JSON binary wire format for HTTP across the V8 <-> Wasm boundary.
//!
//! All integers are little-endian and lengths are byte counts.
//!
//! Request frame (written by JS into `railwork_alloc(len)`):
//! ```text
//! [method_len: u8][method bytes]
//! [path_len: u16][path bytes]
//! [query_len: u16][query bytes]
//! [header_count: u16]([key_len: u16][key bytes][val_len: u16][val bytes])*
//! [body_len: u32][body bytes]
//! ```
//!
//! Response frame (returned as packed `(ptr << 32) | len` `u64`):
//! ```text
//! [status: u16][header_count: u16]
//! ([key_len: u16][key bytes][val_len: u16][val bytes])*
//! [body_len: u32][body bytes]
//! ```

use std::fmt;
use crate::abi_generated::{header as h, http_request_frame as q, http_response_frame as s};

/// A decoded HTTP request. Header names are lower-cased ASCII.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestFrame {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// A decoded HTTP response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseFrame {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbiError {
    /// Input ended before a promised field could be read.
    Truncated(&'static str),
    /// A declared length runs past the end of the buffer.
    LengthOverflow { field: &'static str, declared: usize, available: usize },
    /// Bytes were not valid UTF-8 where text is required.
    InvalidUtf8(&'static str),
    /// A field to encode exceeds its on-wire length width.
    FieldTooLarge { field: &'static str, len: usize },
}

impl fmt::Display for AbiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AbiError::Truncated(field) => write!(f, "truncated frame while reading {}", field),
            AbiError::LengthOverflow { field, declared, available } => write!(
                f,
                "field {} declares {} bytes but only {} remain",
                field, declared, available
            ),
            AbiError::InvalidUtf8(field) => write!(f, "field {} is not valid UTF-8", field),
            AbiError::FieldTooLarge { field, len } => {
                write!(f, "field {} is {} bytes, exceeding its length width", field, len)
            }
        }
    }
}

impl std::error::Error for AbiError {}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize, field: &'static str) -> Result<&'a [u8], AbiError> {
        if self.remaining() < n {
            return Err(AbiError::LengthOverflow {
                field,
                declared: n,
                available: self.remaining(),
            });
        }
        let slice = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn uint<const N: usize>(&mut self, field: &'static str) -> Result<u32, AbiError> {
        let mut bytes = [0; 4];
        bytes[..N].copy_from_slice(self.take(N, field)?);
        Ok(u32::from_le_bytes(bytes))
    }
    fn bytes(&mut self, len: usize, field: &'static str) -> Result<&'a [u8], AbiError> {
        self.take(len, field)
    }

    fn text(&mut self, len: usize, field: &'static str) -> Result<String, AbiError> {
        let raw = self.take(len, field)?;
        std::str::from_utf8(raw)
            .map(|s| s.to_owned())
            .map_err(|_| AbiError::InvalidUtf8(field))
    }

    fn is_empty(&self) -> bool {
        self.remaining() == 0
    }
}

fn push_uint<const N: usize>(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes()[..N]);
}

const fn max_uint(bytes: usize) -> usize {
    (u32::MAX >> (32 - bytes * 8)) as usize
}
fn check_len(field: &'static str, len: usize, max: usize) -> Result<(), AbiError> {
    if len > max {
        Err(AbiError::FieldTooLarge { field, len })
    } else {
        Ok(())
    }
}

/// Decode a request frame. Trailing garbage after the body is rejected so a
/// corrupted JS buffer fails fast instead of dispatching a half-request.
pub fn decode_request(buf: &[u8]) -> Result<RequestFrame, AbiError> {
    let mut r = Reader::new(buf);

    let method_len = r.uint::<{ q::METHOD }>("method_len")? as usize;
    let method = r.text(method_len, "method")?;

    let path_len = r.uint::<{ q::PATH }>("path_len")? as usize;
    let path = r.text(path_len, "path")?;

    let query_len = r.uint::<{ q::QUERY }>("query_len")? as usize;
    let query = r.text(query_len, "query")?;

    let header_count = r.uint::<{ q::HEADERS }>("header_count")? as usize;
    let mut headers = Vec::with_capacity(header_count);
    for _ in 0..header_count {
        let key_len = r.uint::<{ h::KEY }>("header_key_len")? as usize;
        let key = r.text(key_len, "header_key")?;
        let val_len = r.uint::<{ h::VALUE }>("header_val_len")? as usize;
        let val = r.text(val_len, "header_val")?;
        headers.push((key.to_ascii_lowercase(), val));
    }

    let body_len = r.uint::<{ q::BODY }>("body_len")? as usize;
    let body = r.bytes(body_len, "body")?.to_vec();

    if !r.is_empty() {
        return Err(AbiError::LengthOverflow {
            field: "trailing_bytes",
            declared: r.remaining(),
            available: 0,
        });
    }

    Ok(RequestFrame { method, path, query, headers, body })
}

/// Encode a request frame (used by tests and embedders; the JS host mirrors
/// this byte-for-byte).
pub fn encode_request(req: &RequestFrame) -> Result<Vec<u8>, AbiError> {
    check_len("method", req.method.len(), max_uint(q::METHOD))?;
    check_len("path", req.path.len(), max_uint(q::PATH))?;
    check_len("query", req.query.len(), max_uint(q::QUERY))?;
    check_len("header_count", req.headers.len(), max_uint(q::HEADERS))?;
    for (k, v) in &req.headers {
        check_len("header_key", k.len(), max_uint(h::KEY))?;
        check_len("header_val", v.len(), max_uint(h::VALUE))?;
    }
    check_len("body", req.body.len(), max_uint(q::BODY))?;

    let mut out = Vec::with_capacity(
        1 + req.method.len()
            + 2 + req.path.len()
            + 2 + req.query.len()
            + 2
            + req.body.len()
            + 4,
    );
    push_uint::<{ q::METHOD }>(&mut out, req.method.len() as u32);
    out.extend_from_slice(req.method.as_bytes());
    push_uint::<{ q::PATH }>(&mut out, req.path.len() as u32);
    out.extend_from_slice(req.path.as_bytes());
    push_uint::<{ q::QUERY }>(&mut out, req.query.len() as u32);
    out.extend_from_slice(req.query.as_bytes());
    push_uint::<{ q::HEADERS }>(&mut out, req.headers.len() as u32);
    for (k, v) in &req.headers {
        push_uint::<{ h::KEY }>(&mut out, k.len() as u32);
        out.extend_from_slice(k.as_bytes());
        push_uint::<{ h::VALUE }>(&mut out, v.len() as u32);
        out.extend_from_slice(v.as_bytes());
    }
    push_uint::<{ q::BODY }>(&mut out, req.body.len() as u32);
    out.extend_from_slice(&req.body);
    Ok(out)
}

/// Encode a response frame.
pub fn encode_response(resp: &ResponseFrame) -> Result<Vec<u8>, AbiError> {
    check_len("header_count", resp.headers.len(), max_uint(s::HEADERS))?;
    for (k, v) in &resp.headers {
        check_len("header_key", k.len(), max_uint(h::KEY))?;
        check_len("header_val", v.len(), max_uint(h::VALUE))?;
    }
    check_len("body", resp.body.len(), max_uint(s::BODY))?;

    let mut out = Vec::with_capacity(2 + 2 + resp.body.len() + 4);
    push_uint::<{ s::STATUS }>(&mut out, resp.status as u32);
    push_uint::<{ s::HEADERS }>(&mut out, resp.headers.len() as u32);
    for (k, v) in &resp.headers {
        push_uint::<{ h::KEY }>(&mut out, k.len() as u32);
        out.extend_from_slice(k.as_bytes());
        push_uint::<{ h::VALUE }>(&mut out, v.len() as u32);
        out.extend_from_slice(v.as_bytes());
    }
    push_uint::<{ s::BODY }>(&mut out, resp.body.len() as u32);
    out.extend_from_slice(&resp.body);
    Ok(out)
}

/// Decode a response frame (used by tests and embedders).
pub fn decode_response(buf: &[u8]) -> Result<ResponseFrame, AbiError> {
    let mut r = Reader::new(buf);
    let status = r.uint::<{ s::STATUS }>("status")? as u16;
    let header_count = r.uint::<{ s::HEADERS }>("header_count")? as usize;
    let mut headers = Vec::with_capacity(header_count);
    for _ in 0..header_count {
        let key_len = r.uint::<{ h::KEY }>("header_key_len")? as usize;
        let key = r.text(key_len, "header_key")?;
        let val_len = r.uint::<{ h::VALUE }>("header_val_len")? as usize;
        let val = r.text(val_len, "header_val")?;
        headers.push((key, val));
    }
    let body_len = r.uint::<{ s::BODY }>("body_len")? as usize;
    let body = r.bytes(body_len, "body")?.to_vec();
    if !r.is_empty() {
        return Err(AbiError::LengthOverflow {
            field: "trailing_bytes",
            declared: r.remaining(),
            available: 0,
        });
    }
    Ok(ResponseFrame { status, headers, body })
}

impl ResponseFrame {
    /// Plain-text error response used for ABI / Ruby failures.
    pub fn plain_text(status: u16, message: &str) -> Self {
        Self {
            status,
            headers: vec![
                ("content-type".to_string(), "text/plain; charset=utf-8".to_string()),
                ("content-length".to_string(), message.len().to_string()),
            ],
            body: message.as_bytes().to_vec(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_bytes_match_v01_fixture() {
        let expected = b"\x03GET\x03\x00/\xc3\xa9\x03\x00x=1\x01\x00\x01\x00x\x01\x00v\x02\x00\x00\x00\x00\xff";
        let req = RequestFrame {
            method: "GET".into(), path: "/\u{e9}".into(), query: "x=1".into(),
            headers: vec![("x".into(), "v".into())], body: vec![0, 255],
        };
        assert_eq!(encode_request(&req).unwrap(), expected);
        assert_eq!(decode_request(expected).unwrap(), req);
    }

    fn sample_request() -> RequestFrame {
        RequestFrame {
            method: "POST".into(),
            path: "/users/42".into(),
            query: "a=1&b=2".into(),
            headers: vec![
                ("host".into(), "example.test".into()),
                ("content-type".into(), "application/octet-stream".into()),
            ],
            body: vec![0x00, 0xff, 0x10, b'x'],
        }
    }

    #[test]
    fn request_round_trip() {
        let req = sample_request();
        let encoded = encode_request(&req).unwrap();
        let decoded = decode_request(&encoded).unwrap();
        assert_eq!(decoded, req);
    }

    #[test]
    fn response_round_trip() {
        let resp = ResponseFrame {
            status: 201,
            headers: vec![("location".into(), "/users/42".into())],
            body: b"created".to_vec(),
        };
        let encoded = encode_response(&resp).unwrap();
        let decoded = decode_response(&encoded).unwrap();
        assert_eq!(decoded, resp);
    }

    #[test]
    fn truncated_request_is_rejected() {
        let mut encoded = encode_request(&sample_request()).unwrap();
        encoded.truncate(3);
        assert!(matches!(decode_request(&encoded), Err(AbiError::LengthOverflow { .. })));
    }

    #[test]
    fn oversized_field_is_rejected() {
        let mut req = sample_request();
        req.path = "a".repeat(70_000);
        assert!(matches!(
            encode_request(&req),
            Err(AbiError::FieldTooLarge { field: "path", .. })
        ));
    }

    #[test]
    fn header_names_are_lower_cased() {
        // Rebuild with an upper-case key; decode must lower-case it.
        let mut req = sample_request();
        req.headers[0].0 = "HOST".into();
        let encoded = encode_request(&req).unwrap();
        let decoded = decode_request(&encoded).unwrap();
        assert_eq!(decoded.headers[0].0, "host");
    }
}
