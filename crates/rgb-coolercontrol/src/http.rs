use crate::error::{CoolerControlError, Result};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// CoolerControl is a local HTTP API. rgb-master never speaks TLS to it and
/// never sends the access token off the loopback interface.
pub const MAX_HTTP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

pub fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>()
        .map(|addr| addr.is_loopback())
        .unwrap_or(false)
}

fn reject_http_token(value: &str, what: &str) -> Result<()> {
    if value.is_empty()
        || value
            .bytes()
            .any(|byte| byte == b'\r' || byte == b'\n' || byte == b' ' || byte == b'\0')
    {
        return Err(CoolerControlError::msg(format!(
            "invalid CoolerControl {what}"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn cookies(&self) -> Vec<(String, String)> {
        let mut cookies = Vec::new();
        for (name, value) in &self.headers {
            if name == "set-cookie" {
                if let Some(pair) = value.split(';').next() {
                    if let Some((cookie_name, cookie_value)) = pair.split_once('=') {
                        cookies.push((
                            cookie_name.trim().to_string(),
                            cookie_value.trim().to_string(),
                        ));
                    }
                }
            }
        }
        cookies
    }
}

pub fn request(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<HttpResponse> {
    if !is_loopback_host(host) {
        return Err(CoolerControlError::msg(format!(
            "CoolerControl host must be loopback, got {host}"
        )));
    }
    reject_http_token(host, "host")?;
    reject_http_token(method, "method")?;
    if !path.starts_with('/') || path.bytes().any(|byte| byte == b'\r' || byte == b'\n') {
        return Err(CoolerControlError::msg("invalid CoolerControl path"));
    }
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|err| CoolerControlError::Unreachable(err.to_string()))?
        .find(|addr| addr.ip().is_loopback())
        .ok_or_else(|| CoolerControlError::Unreachable(format!("no loopback address for {host}:{port}")))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|err| CoolerControlError::Unreachable(err.to_string()))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    let payload = body.unwrap_or(&[]);
    request.push_str(&format!("Content-Length: {}\r\n\r\n", payload.len()));
    stream.write_all(request.as_bytes())?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()?;
    read_response(&mut stream)
}

fn read_response(stream: &mut TcpStream) -> Result<HttpResponse> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_HTTP_RESPONSE_BYTES {
            return Err(CoolerControlError::msg(
                "CoolerControl HTTP response exceeds size limit",
            ));
        }
        if let Some(header_end) = find_header_end(&buf) {
            let headers = parse_headers(&buf[..header_end])?;
            let body_start = header_end + 4;
            if let Some(len) = content_length(&headers) {
                if body_start.saturating_add(len) > MAX_HTTP_RESPONSE_BYTES {
                    return Err(CoolerControlError::msg(
                        "CoolerControl HTTP response exceeds size limit",
                    ));
                }
                while buf.len() < body_start + len {
                    let n = stream.read(&mut tmp)?;
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.len() > MAX_HTTP_RESPONSE_BYTES {
                        return Err(CoolerControlError::msg(
                            "CoolerControl HTTP response exceeds size limit",
                        ));
                    }
                }
                let body = buf.get(body_start..body_start + len).unwrap_or(&[]).to_vec();
                return Ok(HttpResponse {
                    status: headers.0,
                    headers: headers.1,
                    body,
                });
            }
        }
    }
    if buf.is_empty() {
        return Err(CoolerControlError::Unreachable(
            "CoolerControl closed the connection".into(),
        ));
    }
    let header_end = find_header_end(&buf).ok_or_else(|| {
        CoolerControlError::msg("CoolerControl returned a truncated HTTP response")
    })?;
    let headers = parse_headers(&buf[..header_end])?;
    Ok(HttpResponse {
        status: headers.0,
        headers: headers.1,
        body: buf[header_end + 4..].to_vec(),
    })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

fn parse_headers(raw: &[u8]) -> Result<(u16, BTreeMap<String, String>)> {
    let text = String::from_utf8_lossy(raw);
    let mut lines = text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| CoolerControlError::msg("missing HTTP status line"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| CoolerControlError::msg(format!("bad HTTP status line: {status_line}")))?;
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let key = name.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            headers
                .entry(key)
                .and_modify(|existing: &mut String| {
                    existing.push('\n');
                    existing.push_str(&value);
                })
                .or_insert(value);
        }
    }
    Ok((status, headers))
}

fn content_length(headers: &(u16, BTreeMap<String, String>)) -> Option<usize> {
    headers
        .1
        .get("content-length")
        .and_then(|value| value.parse().ok())
}

pub fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

pub fn basic_auth(username: &str, password: &str) -> String {
    format!(
        "Basic {}",
        base64_encode(format!("{username}:{password}").as_bytes())
    )
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}
