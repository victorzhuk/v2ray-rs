use std::collections::HashMap;

use thiserror::Error;
use v2ray_rs_core::models::{
    GrpcSettings, H2Settings, ProxyNode, TlsSettings, TransportSettings, VmessConfig, WsSettings,
    XhttpSettings,
};

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("unsupported URI scheme: {0}")]
    UnsupportedScheme(String),
    #[error("invalid URI format: {0}")]
    InvalidFormat(String),
}

/// Backends expect a bare IPv6 literal in stored addresses; URI authorities and
/// JSON profiles may carry the RFC 3986 bracketed form.
pub(crate) fn normalize_host(host: &str) -> String {
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'))
        && inner.parse::<std::net::Ipv6Addr>().is_ok()
    {
        return inner.to_string();
    }
    host.to_string()
}

fn strip_scheme<'a>(uri: &'a str, scheme: &str) -> Result<&'a str, ParseError> {
    let (actual, rest) = uri
        .split_once("://")
        .ok_or_else(|| ParseError::InvalidFormat(format!("missing {scheme}:// prefix")))?;
    if !actual.eq_ignore_ascii_case(scheme) {
        return Err(ParseError::InvalidFormat(format!(
            "missing {scheme}:// prefix"
        )));
    }
    Ok(rest)
}

fn percent_decode_component(value: &str) -> String {
    percent_encoding::percent_decode_str(value)
        .decode_utf8_lossy()
        .into_owned()
}

pub(crate) enum SecurityMode {
    None,
    Tls,
    Reality,
}

pub(crate) fn parse_security_mode(
    raw: Option<&str>,
    implicit_tls: bool,
) -> Result<SecurityMode, String> {
    match raw {
        None | Some("") => Ok(if implicit_tls {
            SecurityMode::Tls
        } else {
            SecurityMode::None
        }),
        Some(s) if s.eq_ignore_ascii_case("none") => Ok(SecurityMode::None),
        Some(s) if s.eq_ignore_ascii_case("tls") => Ok(SecurityMode::Tls),
        Some(s) if s.eq_ignore_ascii_case("reality") => Ok(SecurityMode::Reality),
        Some(other) => Err(format!("unknown security value: {other}")),
    }
}

pub(crate) fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

pub(crate) fn parse_alter_id(value: Option<&serde_json::Value>) -> Result<u32, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(0),
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| format!("alterId out of range: {n}")),
        Some(serde_json::Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(0)
            } else {
                trimmed
                    .parse::<u32>()
                    .map_err(|_| format!("invalid alterId: {s}"))
            }
        }
        Some(other) => Err(format!("invalid alterId: {other}")),
    }
}

pub fn parse_uri(uri: &str) -> Result<ProxyNode, ParseError> {
    let scheme = uri.split("://").next().unwrap_or("").to_lowercase();

    let node = match scheme.as_str() {
        "vless" => parse_vless(uri),
        "vmess" => parse_vmess(uri),
        "ss" => parse_ss(uri),
        "trojan" => parse_trojan(uri),
        other => Err(ParseError::UnsupportedScheme(truncate_raw(other))),
    }?;
    node.validate()
        .map_err(|e| ParseError::InvalidFormat(e.to_string()))?;
    Ok(node)
}

fn parse_url_transport(params: &HashMap<String, String>) -> Result<TransportSettings, ParseError> {
    let transport = match params.get("type").map(String::as_str) {
        None | Some("") | Some("tcp") => TransportSettings::Tcp,
        Some("ws") => {
            let path = params.get("path").cloned().unwrap_or_default();
            let host = params.get("host").and_then(|h| non_empty(h));
            TransportSettings::Ws(WsSettings {
                path,
                host,
                headers: Default::default(),
            })
        }
        Some("grpc") => {
            let service_name = params.get("serviceName").cloned().unwrap_or_default();
            TransportSettings::Grpc(GrpcSettings {
                service_name,
                multi_mode: false,
            })
        }
        Some("h2") | Some("http") => {
            let host = params
                .get("host")
                .and_then(|h| non_empty(h))
                .into_iter()
                .collect();
            let path = params.get("path").cloned().unwrap_or_default();
            TransportSettings::H2(H2Settings { host, path })
        }
        Some("xhttp") | Some("splithttp") => TransportSettings::Xhttp(XhttpSettings {
            path: params.get("path").cloned().unwrap_or_default(),
            host: params.get("host").and_then(|h| non_empty(h)),
            mode: params
                .get("mode")
                .filter(|mode| !mode.is_empty())
                .cloned()
                .unwrap_or_else(|| "auto".to_string()),
        }),
        Some(other) => {
            return Err(ParseError::InvalidFormat(format!(
                "unsupported transport: {other}"
            )));
        }
    };
    Ok(transport)
}

fn parse_url_tls(
    params: &HashMap<String, String>,
    implicit_tls: bool,
) -> Result<Option<TlsSettings>, ParseError> {
    if params
        .get("allowInsecure")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
    {
        return Err(ParseError::InvalidFormat(
            "allowInsecure disables TLS certificate verification".into(),
        ));
    }
    match parse_security_mode(params.get("security").map(String::as_str), implicit_tls)
        .map_err(ParseError::InvalidFormat)?
    {
        SecurityMode::None => Ok(None),
        SecurityMode::Tls => build_url_tls(params, false),
        SecurityMode::Reality => build_url_tls(params, true),
    }
}

fn build_url_tls(
    params: &HashMap<String, String>,
    reality: bool,
) -> Result<Option<TlsSettings>, ParseError> {
    let server_name = params.get("sni").and_then(|s| non_empty(s));
    let alpn = params
        .get("alpn")
        .map(|a| {
            a.split(',')
                .map(|s| s.to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let fingerprint = params.get("fp").and_then(|s| non_empty(s));
    let public_key = params.get("pbk").and_then(|s| non_empty(s));
    let short_id = params.get("sid").and_then(|s| non_empty(s));
    let spider_x = params.get("spx").and_then(|s| non_empty(s));
    Ok(Some(TlsSettings {
        server_name,
        alpn,
        verify: true,
        fingerprint,
        reality,
        public_key,
        short_id,
        spider_x,
    }))
}

fn parse_vless(uri: &str) -> Result<ProxyNode, ParseError> {
    use v2ray_rs_core::models::VlessConfig;

    let url = url::Url::parse(uri).map_err(|e| ParseError::InvalidFormat(e.to_string()))?;

    let uuid = percent_decode_component(url.username());
    if uuid.is_empty() {
        return Err(ParseError::InvalidFormat("missing UUID".into()));
    }

    let address = url
        .host_str()
        .ok_or_else(|| ParseError::InvalidFormat("missing host".into()))
        .map(normalize_host)?;
    let port = url
        .port()
        .ok_or_else(|| ParseError::InvalidFormat("missing port".into()))?;

    let remark = percent_decode_fragment(url.fragment());

    let params: HashMap<String, String> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let transport = parse_url_transport(&params)?;
    let tls = parse_url_tls(&params, false)?;

    let flow = params.get("flow").and_then(|s| non_empty(s));
    let encryption = params.get("encryption").and_then(|s| non_empty(s));

    Ok(ProxyNode::Vless(VlessConfig {
        address,
        port,
        uuid,
        encryption,
        flow,
        transport,
        tls,
        remark,
    }))
}

fn parse_vmess(uri: &str) -> Result<ProxyNode, ParseError> {
    const MAX_VMESS_PAYLOAD: usize = 64 * 1024; // 64 KB
    const MAX_VMESS_ENCODED: usize = MAX_VMESS_PAYLOAD.div_ceil(3) * 4;

    let encoded = strip_scheme(uri, "vmess")?;
    let encoded = encoded.trim();
    if encoded.len() > MAX_VMESS_ENCODED {
        return Err(ParseError::InvalidFormat(format!(
            "vmess payload too large: {} encoded bytes",
            encoded.len()
        )));
    }

    let decoded = crate::fetch::decode_base64_tolerant(encoded)
        .map_err(|e| ParseError::InvalidFormat(format!("base64 decode failed: {e}")))?;

    if decoded.len() > MAX_VMESS_PAYLOAD {
        return Err(ParseError::InvalidFormat(format!(
            "vmess payload too large: {} bytes",
            decoded.len()
        )));
    }

    let json: serde_json::Value = serde_json::from_slice(&decoded)
        .map_err(|e| ParseError::InvalidFormat(format!("invalid JSON: {e}")))?;

    let address = normalize_host(
        json["add"]
            .as_str()
            .ok_or_else(|| ParseError::InvalidFormat("missing 'add' field".into()))?,
    );
    let raw_port = json["port"]
        .as_u64()
        .or_else(|| json["port"].as_str().and_then(|s| s.parse().ok()))
        .ok_or_else(|| ParseError::InvalidFormat("missing 'port' field".into()))?;
    let port = u16::try_from(raw_port)
        .map_err(|_| ParseError::InvalidFormat(format!("port out of range: {raw_port}")))?;
    let uuid = json["id"]
        .as_str()
        .ok_or_else(|| ParseError::InvalidFormat("missing 'id' field".into()))?
        .to_owned();
    let remark = json["ps"].as_str().and_then(non_empty);

    let transport = match json["net"].as_str().filter(|net| !net.is_empty()) {
        None | Some("tcp") => TransportSettings::Tcp,
        Some("ws") => {
            let path = json["path"].as_str().unwrap_or("").to_owned();
            let host = json["host"].as_str().and_then(non_empty);
            TransportSettings::Ws(WsSettings {
                path,
                host,
                headers: Default::default(),
            })
        }
        Some("grpc") => {
            let service_name = json["path"].as_str().unwrap_or("").to_owned();
            TransportSettings::Grpc(GrpcSettings {
                service_name,
                multi_mode: false,
            })
        }
        Some("h2") | Some("http") => {
            let host = json["host"]
                .as_str()
                .and_then(non_empty)
                .into_iter()
                .collect();
            let path = json["path"].as_str().unwrap_or("").to_owned();
            TransportSettings::H2(H2Settings { host, path })
        }
        Some("xhttp") | Some("splithttp") => TransportSettings::Xhttp(XhttpSettings {
            path: json["path"].as_str().unwrap_or("").to_owned(),
            host: json["host"].as_str().and_then(non_empty),
            mode: json["mode"]
                .as_str()
                .filter(|mode| !mode.is_empty())
                .unwrap_or("auto")
                .to_string(),
        }),
        Some(other) => {
            return Err(ParseError::InvalidFormat(format!(
                "unsupported transport: {other}"
            )));
        }
    };

    let raw_tls = match json.get("tls") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => Some(s.as_str()),
        Some(other) => {
            return Err(ParseError::InvalidFormat(format!(
                "unknown security value: {other}"
            )));
        }
    };
    let tls_mode = parse_security_mode(raw_tls, false).map_err(ParseError::InvalidFormat)?;
    let tls = match tls_mode {
        SecurityMode::None => None,
        SecurityMode::Tls | SecurityMode::Reality => {
            let insecure = json["allowInsecure"].as_bool().unwrap_or(false)
                || json["allowInsecure"]
                    .as_str()
                    .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
            if insecure {
                return Err(ParseError::InvalidFormat(
                    "allowInsecure disables TLS certificate verification".into(),
                ));
            }
            let server_name = json["sni"]
                .as_str()
                .and_then(non_empty)
                .or_else(|| json["host"].as_str().and_then(non_empty));
            let fingerprint = json["fp"]
                .as_str()
                .and_then(non_empty)
                .or_else(|| json["fingerprint"].as_str().and_then(non_empty));
            let alpn = json["alpn"]
                .as_str()
                .map(|a| {
                    a.split(',')
                        .map(|s| s.to_owned())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            Some(TlsSettings {
                server_name,
                alpn,
                verify: true,
                fingerprint,
                reality: matches!(tls_mode, SecurityMode::Reality),
                public_key: json["pbk"].as_str().and_then(non_empty),
                short_id: json["sid"].as_str().and_then(non_empty),
                spider_x: json["spx"].as_str().and_then(non_empty),
            })
        }
    };

    let alter_id = parse_alter_id(json.get("aid")).map_err(ParseError::InvalidFormat)?;
    let security = json["scy"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("auto")
        .to_owned();

    Ok(ProxyNode::Vmess(VmessConfig {
        address,
        port,
        uuid,
        alter_id,
        security,
        transport,
        tls,
        remark,
    }))
}

fn parse_ss(uri: &str) -> Result<ProxyNode, ParseError> {
    use v2ray_rs_core::models::ShadowsocksConfig;

    let without_scheme = strip_scheme(uri, "ss")?;

    let (userinfo_part, host_part) = without_scheme
        .split_once('@')
        .ok_or_else(|| ParseError::InvalidFormat("missing '@' separator".into()))?;

    let decoded = crate::fetch::decode_base64_tolerant(userinfo_part.trim())
        .map_err(|e| ParseError::InvalidFormat(format!("base64 decode failed: {e}")))?;
    let userinfo = String::from_utf8(decoded)
        .map_err(|e| ParseError::InvalidFormat(format!("invalid UTF-8: {e}")))?;

    let (method, password) = userinfo
        .split_once(':')
        .ok_or_else(|| ParseError::InvalidFormat("missing method:password".into()))?;

    let (host_port, fragment) = host_part.split_once('#').unzip();
    let host_port = host_port.unwrap_or(host_part);

    let parsed = url::Url::parse(&format!("ss://{host_port}"))
        .map_err(|e| ParseError::InvalidFormat(format!("invalid host:port: {e}")))?;
    if parsed
        .query_pairs()
        .any(|(k, v)| k.eq_ignore_ascii_case("plugin") && !v.trim().is_empty())
    {
        return Err(ParseError::InvalidFormat(
            "SIP002 Shadowsocks plugin parameter is not supported".into(),
        ));
    }
    let address = parsed
        .host_str()
        .ok_or_else(|| ParseError::InvalidFormat("missing host".into()))
        .map(normalize_host)?;
    let port = parsed
        .port()
        .ok_or_else(|| ParseError::InvalidFormat("missing port".into()))?;

    let remark = percent_decode_fragment(fragment);

    Ok(ProxyNode::Shadowsocks(ShadowsocksConfig {
        address: address.to_owned(),
        port,
        method: method.to_owned(),
        password: password.to_owned(),
        remark,
    }))
}

fn parse_trojan(uri: &str) -> Result<ProxyNode, ParseError> {
    use v2ray_rs_core::models::TrojanConfig;

    let url = url::Url::parse(uri).map_err(|e| ParseError::InvalidFormat(e.to_string()))?;

    let raw_userinfo = match url.password() {
        Some(pass) => format!("{}:{pass}", url.username()),
        None => url.username().to_owned(),
    };
    let password = percent_decode_component(&raw_userinfo);
    if password.is_empty() {
        return Err(ParseError::InvalidFormat("missing password".into()));
    }

    let address = url
        .host_str()
        .ok_or_else(|| ParseError::InvalidFormat("missing host".into()))
        .map(normalize_host)?;
    let port = url
        .port()
        .ok_or_else(|| ParseError::InvalidFormat("missing port".into()))?;

    let remark = percent_decode_fragment(url.fragment());

    let params: HashMap<String, String> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let transport = parse_url_transport(&params)?;
    let mut tls = parse_url_tls(&params, true)?;
    if let Some(tls) = tls.as_mut()
        && tls.server_name.is_none()
    {
        tls.server_name = Some(address.clone());
    }

    Ok(ProxyNode::Trojan(TrojanConfig {
        address,
        port,
        password,
        transport,
        tls,
        remark,
    }))
}

pub(crate) const MAX_RAW_ECHO_CHARS: usize = 200;
pub(crate) const MAX_SUBSCRIPTION_LINE_LENGTH: usize = 128 * 1024;
pub(crate) const MAX_RECORDED_FAILURES: usize = 100;

pub(crate) fn truncate_raw(s: &str) -> String {
    truncate_raw_to(s, MAX_RAW_ECHO_CHARS)
}

pub(crate) fn truncate_raw_to(s: &str, max_chars: usize) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let mut remaining = max_chars;
    for ch in s.chars() {
        let before = out.len();
        if ch.is_control() {
            let _ = write!(out, "{}", ch.escape_default());
        } else {
            out.push(ch);
        }
        let added = out[before..].chars().count();
        if added > remaining {
            out.truncate(before);
            out.push_str("...");
            return out;
        }
        remaining -= added;
    }
    out
}

#[derive(Default)]
pub struct ImportResult {
    pub nodes: Vec<v2ray_rs_core::models::SubscriptionNode>,
    pub errors: Vec<(String, ParseError)>,
    pub omitted_failures: usize,
}

impl ImportResult {
    pub(crate) fn record_error(&mut self, uri: String, error: ParseError) {
        if self.errors.len() >= MAX_RECORDED_FAILURES {
            self.omitted_failures += 1;
            return;
        }
        let uri = truncate_raw(&uri);
        let error = match error {
            ParseError::UnsupportedScheme(scheme) => {
                ParseError::UnsupportedScheme(truncate_raw(&scheme))
            }
            ParseError::InvalidFormat(reason) => ParseError::InvalidFormat(truncate_raw(&reason)),
        };
        self.errors.push((uri, error));
    }
}

pub fn parse_subscription_uris(uris: &[String]) -> ImportResult {
    let mut result = ImportResult::default();

    for uri in uris {
        if uri.len() > MAX_SUBSCRIPTION_LINE_LENGTH {
            result.record_error(
                uri.clone(),
                ParseError::InvalidFormat(format!(
                    "line exceeds the maximum length of {MAX_SUBSCRIPTION_LINE_LENGTH} bytes"
                )),
            );
            continue;
        }
        match parse_uri(uri) {
            Ok(proxy_node) => {
                if let Err(e) = proxy_node.validate() {
                    log::warn!("skipping invalid node: {e}");
                    result.record_error(uri.clone(), ParseError::InvalidFormat(e.to_string()));
                } else {
                    result
                        .nodes
                        .push(v2ray_rs_core::models::SubscriptionNode::new(proxy_node));
                }
            }
            Err(e) => result.record_error(uri.clone(), e),
        }
    }

    result
}

fn percent_decode_fragment(fragment: Option<&str>) -> Option<String> {
    fragment.map(|f| {
        percent_encoding::percent_decode_str(f)
            .decode_utf8()
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| f.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use v2ray_rs_core::models::TransportSettings;

    #[test]
    fn test_parse_vless_basic() {
        let uri = "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443#Test";
        let result = parse_uri(uri).unwrap();

        match result {
            ProxyNode::Vless(cfg) => {
                assert_eq!(cfg.uuid, "550e8400-e29b-41d4-a716-446655440000");
                assert_eq!(cfg.address, "example.com");
                assert_eq!(cfg.port, 443);
                assert_eq!(cfg.remark, Some("Test".to_string()));
                assert_eq!(cfg.transport, TransportSettings::Tcp);
                assert_eq!(cfg.tls, None);
            }
            _ => panic!("expected VLESS config"),
        }
    }

    #[test]
    fn test_parse_vless_with_ws_tls() {
        let uri = "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?type=ws&host=example.com&path=/ws&security=tls&sni=example.com&fp=chrome&alpn=h2,http/1.1&flow=xtls-rprx-vision&encryption=none#Test";
        let result = parse_uri(uri).unwrap();

        match result {
            ProxyNode::Vless(cfg) => {
                assert_eq!(cfg.uuid, "550e8400-e29b-41d4-a716-446655440000");
                assert_eq!(cfg.encryption, Some("none".to_string()));
                assert_eq!(cfg.flow, Some("xtls-rprx-vision".to_string()));

                match cfg.transport {
                    TransportSettings::Ws(ws) => {
                        assert_eq!(ws.path, "/ws");
                        assert_eq!(ws.host, Some("example.com".to_string()));
                    }
                    _ => panic!("expected WS transport"),
                }

                let tls = cfg.tls.unwrap();
                assert_eq!(tls.server_name, Some("example.com".to_string()));
                assert_eq!(tls.alpn, vec!["h2", "http/1.1"]);
                assert_eq!(tls.fingerprint, Some("chrome".to_string()));
                assert!(tls.verify);
            }
            _ => panic!("expected VLESS config"),
        }
    }

    #[test]
    fn test_parse_vless_with_grpc() {
        let uri = "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?type=grpc&serviceName=MyService&security=tls";
        let result = parse_uri(uri).unwrap();

        match result {
            ProxyNode::Vless(cfg) => {
                match cfg.transport {
                    TransportSettings::Grpc(grpc) => {
                        assert_eq!(grpc.service_name, "MyService");
                    }
                    _ => panic!("expected GRPC transport"),
                }
                assert!(cfg.tls.is_some());
            }
            _ => panic!("expected VLESS config"),
        }
    }

    #[test]
    fn test_parse_vmess_basic() {
        let vmess_json = r#"{"add":"example.com","port":"443","id":"550e8400-e29b-41d4-a716-446655440000","aid":0,"ps":"Test"}"#;
        let encoded = base64::engine::general_purpose::STANDARD.encode(vmess_json);
        let uri = format!("vmess://{}", encoded);

        let result = parse_uri(&uri).unwrap();

        match result {
            ProxyNode::Vmess(cfg) => {
                assert_eq!(cfg.address, "example.com");
                assert_eq!(cfg.port, 443);
                assert_eq!(cfg.uuid, "550e8400-e29b-41d4-a716-446655440000");
                assert_eq!(cfg.alter_id, 0);
                assert_eq!(cfg.remark, Some("Test".to_string()));
            }
            _ => panic!("expected VMess config"),
        }
    }

    #[test]
    fn test_parse_vmess_with_ws_tls() {
        let vmess_json = r#"{"add":"example.com","port":"443","id":"550e8400-e29b-41d4-a716-446655440000","net":"ws","host":"example.com","path":"/ws","tls":"tls","sni":"example.com","ps":"Test"}"#;
        let encoded = base64::engine::general_purpose::STANDARD.encode(vmess_json);
        let uri = format!("vmess://{}", encoded);

        let result = parse_uri(&uri).unwrap();

        match result {
            ProxyNode::Vmess(cfg) => {
                match cfg.transport {
                    TransportSettings::Ws(ws) => {
                        assert_eq!(ws.path, "/ws");
                        assert_eq!(ws.host, Some("example.com".to_string()));
                    }
                    _ => panic!("expected WS transport"),
                }

                let tls = cfg.tls.unwrap();
                assert_eq!(tls.server_name, Some("example.com".to_string()));
            }
            _ => panic!("expected VMess config"),
        }
    }

    #[test]
    fn test_parse_ss_sip002() {
        let userinfo = "aes-256-gcm:password";
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(userinfo);
        let uri = format!("ss://{}@example.com:8388#Test", encoded);

        let result = parse_uri(&uri).unwrap();

        match result {
            ProxyNode::Shadowsocks(cfg) => {
                assert_eq!(cfg.address, "example.com");
                assert_eq!(cfg.port, 8388);
                assert_eq!(cfg.method, "aes-256-gcm");
                assert_eq!(cfg.password, "password");
                assert_eq!(cfg.remark, Some("Test".to_string()));
            }
            _ => panic!("expected Shadowsocks config"),
        }
    }

    #[test]
    fn test_parse_trojan_basic() {
        let uri = "trojan://password@example.com:443#Test";
        let result = parse_uri(uri).unwrap();

        match result {
            ProxyNode::Trojan(cfg) => {
                assert_eq!(cfg.password, "password");
                assert_eq!(cfg.address, "example.com");
                assert_eq!(cfg.port, 443);
                assert_eq!(cfg.remark, Some("Test".to_string()));
                assert!(cfg.tls.is_some());
            }
            _ => panic!("expected Trojan config"),
        }
    }

    #[test]
    fn test_parse_trojan_with_tls() {
        let uri = "trojan://password@example.com:443?security=tls&sni=example.com&alpn=h2#Test";
        let result = parse_uri(uri).unwrap();

        match result {
            ProxyNode::Trojan(cfg) => {
                let tls = cfg.tls.unwrap();
                assert_eq!(tls.server_name, Some("example.com".to_string()));
                assert_eq!(tls.alpn, vec!["h2"]);
            }
            _ => panic!("expected Trojan config"),
        }
    }

    #[test]
    fn test_parse_unknown_scheme() {
        let uri = "http://foo";
        let result = parse_uri(uri);

        match result {
            Err(ParseError::UnsupportedScheme(scheme)) => {
                assert_eq!(scheme, "http");
            }
            _ => panic!("expected UnsupportedScheme error"),
        }
    }

    #[test]
    fn test_parse_vless_missing_uuid() {
        let uri = "vless://@host:443";
        let result = parse_uri(uri);

        match result {
            Err(ParseError::InvalidFormat(msg)) => {
                assert!(msg.contains("UUID"));
            }
            _ => panic!("expected InvalidFormat error"),
        }
    }

    #[test]
    fn test_parse_vless_missing_port() {
        let uri = "vless://550e8400-e29b-41d4-a716-446655440000@host";
        let result = parse_uri(uri);

        match result {
            Err(ParseError::InvalidFormat(msg)) => {
                assert!(msg.contains("port"));
            }
            _ => panic!("expected InvalidFormat error"),
        }
    }

    #[test]
    fn test_parse_vmess_invalid_base64() {
        let uri = "vmess://not-base64!@#$%";
        let result = parse_uri(uri);

        match result {
            Err(ParseError::InvalidFormat(msg)) => {
                assert!(msg.contains("base64"));
            }
            _ => panic!("expected InvalidFormat error"),
        }
    }

    #[test]
    fn test_parse_vmess_missing_fields() {
        let vmess_json = r#"{"port":"443","id":"550e8400-e29b-41d4-a716-446655440000"}"#;
        let encoded = base64::engine::general_purpose::STANDARD.encode(vmess_json);
        let uri = format!("vmess://{}", encoded);

        let result = parse_uri(&uri);

        match result {
            Err(ParseError::InvalidFormat(msg)) => {
                assert!(msg.contains("add"));
            }
            _ => panic!("expected InvalidFormat error"),
        }
    }

    #[test]
    fn test_parse_ss_missing_at() {
        let uri = "ss://base64stuff";
        let result = parse_uri(uri);

        match result {
            Err(ParseError::InvalidFormat(msg)) => {
                assert!(msg.contains("@"));
            }
            _ => panic!("expected InvalidFormat error"),
        }
    }

    #[test]
    fn test_parse_trojan_missing_password() {
        let uri = "trojan://@host:443";
        let result = parse_uri(uri);

        match result {
            Err(ParseError::InvalidFormat(msg)) => {
                assert!(msg.contains("password"));
            }
            _ => panic!("expected InvalidFormat error"),
        }
    }

    #[test]
    fn test_parse_vless_rejects_allow_insecure() {
        for flag in ["1", "true", "TRUE"] {
            let uri = format!(
                "vless://550e8400-e29b-41d4-a716-446655440000@host:443?security=tls&allowInsecure={flag}#Insecure"
            );
            let err = parse_uri(&uri).expect_err("allowInsecure must be rejected");
            assert!(
                err.to_string().contains("allowInsecure"),
                "unexpected error: {err}"
            );
        }
    }

    #[test]
    fn test_parse_trojan_rejects_allow_insecure() {
        let err = parse_uri("trojan://pass@host:443?security=tls&allowInsecure=1")
            .expect_err("allowInsecure must be rejected");
        assert!(err.to_string().contains("allowInsecure"), "{err}");
    }

    #[test]
    fn alpn_empty_tokens_are_dropped() {
        let ProxyNode::Vless(cfg) =
            parse_uri("vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security=tls&alpn=h2,,http/1.1").unwrap()
        else {
            panic!("expected Vless")
        };
        let tls = cfg.tls.expect("tls settings");
        assert_eq!(tls.alpn, vec!["h2".to_string(), "http/1.1".to_string()]);

        let ProxyNode::Vless(cfg) = parse_uri(
            "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security=tls&alpn=h2,",
        )
        .unwrap() else {
            panic!("expected Vless")
        };
        let tls = cfg.tls.expect("tls settings");
        assert_eq!(tls.alpn, vec!["h2".to_string()]);

        let ProxyNode::Vless(cfg) = parse_uri(
            "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security=tls&alpn=",
        )
        .unwrap() else {
            panic!("expected Vless")
        };
        let tls = cfg.tls.expect("tls settings");
        assert!(tls.alpn.is_empty(), "{:?}", tls.alpn);
    }

    #[test]
    fn test_parse_trojan_omitted_security_preserves_tls_params() {
        let ProxyNode::Trojan(cfg) = parse_uri(
            "trojan://pass@example.com:443?sni=sni.example.com&alpn=h2,http/1.1&fp=chrome#node",
        )
        .unwrap() else {
            panic!("expected Trojan")
        };
        let tls = cfg.tls.expect("implicit TLS for Trojan");
        assert!(!tls.reality);
        assert_eq!(tls.server_name.as_deref(), Some("sni.example.com"));
        assert_eq!(tls.alpn, vec!["h2".to_string(), "http/1.1".to_string()]);
        assert_eq!(tls.fingerprint.as_deref(), Some("chrome"));
    }

    #[test]
    fn test_parse_trojan_omitted_security_rejects_allow_insecure() {
        let err = parse_uri("trojan://pass@host:443?allowInsecure=1")
            .expect_err("implicit TLS with allowInsecure must be rejected");
        assert!(err.to_string().contains("allowInsecure"), "{err}");
    }

    #[test]
    fn test_parse_trojan_omitted_security_defaults_server_name() {
        let ProxyNode::Trojan(cfg) = parse_uri("trojan://pass@example.com:443").unwrap() else {
            panic!("expected Trojan")
        };
        let tls = cfg.tls.expect("implicit TLS for Trojan");
        assert_eq!(tls.server_name.as_deref(), Some("example.com"));
    }

    #[test]
    fn test_parse_trojan_unknown_security_is_rejected() {
        let err = parse_uri("trojan://pass@host:443?security=bogus")
            .expect_err("unknown security must be rejected");
        assert!(err.to_string().contains("bogus"), "{err}");
    }

    #[test]
    fn test_parse_trojan_security_none_yields_no_tls() {
        let ProxyNode::Trojan(cfg) =
            parse_uri("trojan://pass@example.com:443?security=none").unwrap()
        else {
            panic!("expected Trojan")
        };
        assert!(cfg.tls.is_none());
    }

    #[test]
    fn test_parse_vless_security_none_yields_no_tls() {
        let ProxyNode::Vless(cfg) =
            parse_uri("vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security=none")
                .unwrap()
        else {
            panic!("expected VLESS")
        };
        assert!(cfg.tls.is_none());
    }

    #[test]
    fn test_parse_trojan_explicit_tls_defaults_server_name() {
        let ProxyNode::Trojan(cfg) =
            parse_uri("trojan://pass@example.com:443?security=tls").unwrap()
        else {
            panic!("expected Trojan")
        };
        let tls = cfg.tls.expect("explicit tls yields settings");
        assert_eq!(tls.server_name, Some("example.com".to_string()));
    }

    #[test]
    fn test_allow_insecure_uri_does_not_block_valid_uris() {
        let uris = vec![
            "vless://550e8400-e29b-41d4-a716-446655440000@host:443?security=tls&allowInsecure=1"
                .to_string(),
            "vless://550e8400-e29b-41d4-a716-446655440000@host:443".to_string(),
        ];
        let result = parse_subscription_uris(&uris);
        assert_eq!(result.nodes.len(), 1);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].1.to_string().contains("allowInsecure"));
    }

    #[test]
    fn test_parse_uri_dispatches_correctly() {
        let vless_uri = "vless://550e8400-e29b-41d4-a716-446655440000@host:443";
        let vmess_json =
            r#"{"add":"host","port":"443","id":"550e8400-e29b-41d4-a716-446655440000"}"#;
        let vmess_uri = format!(
            "vmess://{}",
            base64::engine::general_purpose::STANDARD.encode(vmess_json)
        );
        let ss_userinfo = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("method:pass");
        let ss_uri = format!("ss://{}@host:8388", ss_userinfo);
        let trojan_uri = "trojan://pass@host:443";

        assert!(matches!(parse_uri(vless_uri), Ok(ProxyNode::Vless(_))));
        assert!(matches!(parse_uri(&vmess_uri), Ok(ProxyNode::Vmess(_))));
        assert!(matches!(parse_uri(&ss_uri), Ok(ProxyNode::Shadowsocks(_))));
        assert!(matches!(parse_uri(trojan_uri), Ok(ProxyNode::Trojan(_))));
    }

    #[test]
    fn test_parse_vless_ipv6_stores_bare_literal() {
        let node = parse_uri(
            "vless://550e8400-e29b-41d4-a716-446655440000@[2001:db8::1]:443?security=tls#v6",
        )
        .unwrap();
        assert_eq!(node.address(), "2001:db8::1");
        assert!(node.validate().is_ok());
    }

    #[test]
    fn test_parse_vless_xhttp_transport() {
        let uri = "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?type=xhttp&path=%2Fsplit&host=cdn.example.com&mode=packet-up";
        let ProxyNode::Vless(cfg) = parse_uri(uri).unwrap() else {
            panic!("expected VLESS")
        };
        assert_eq!(
            cfg.transport,
            TransportSettings::Xhttp(XhttpSettings {
                path: "/split".into(),
                host: Some("cdn.example.com".into()),
                mode: "packet-up".into(),
            })
        );
    }

    #[test]
    fn test_parse_unknown_transport_is_rejected() {
        for kind in ["httpupgrade", "kcp"] {
            let uri =
                format!("vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?type={kind}");
            let err = parse_uri(&uri).unwrap_err();
            assert!(
                err.to_string().contains("unsupported transport"),
                "unexpected error for {kind}: {err}"
            );
        }
    }

    #[test]
    fn test_parse_uppercase_vmess_and_ss_schemes() {
        let vmess_json =
            r#"{"add":"host","port":"443","id":"550e8400-e29b-41d4-a716-446655440000"}"#;
        let vmess_uri = format!(
            "VMESS://{}",
            base64::engine::general_purpose::STANDARD.encode(vmess_json)
        );
        assert!(matches!(parse_uri(&vmess_uri), Ok(ProxyNode::Vmess(_))));

        let ss_userinfo = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("method:pass");
        let ss_uri = format!("SS://{}@host:8388", ss_userinfo);
        assert!(matches!(parse_uri(&ss_uri), Ok(ProxyNode::Shadowsocks(_))));
    }

    #[test]
    fn test_parse_trojan_defaults_tls_and_decodes_password() {
        let ProxyNode::Trojan(cfg) =
            parse_uri("trojan://secret%40pass@example.com:8443#node").unwrap()
        else {
            panic!("expected Trojan")
        };
        assert_eq!(cfg.password, "secret@pass");
        let tls = cfg.tls.expect("TLS must default on for Trojan");
        assert!(tls.verify);
        assert_eq!(tls.server_name.as_deref(), Some("example.com"));
    }

    #[test]
    fn test_parse_vmess_rejects_oversized_payload_and_port() {
        let oversized = format!("vmess://{}", "A".repeat((70 * 1024usize).div_ceil(3) * 4));
        assert!(parse_uri(&oversized).is_err());

        let bad_port =
            r#"{"add":"host","port":"70000","id":"550e8400-e29b-41d4-a716-446655440000"}"#;
        let uri = format!(
            "vmess://{}",
            base64::engine::general_purpose::STANDARD.encode(bad_port)
        );
        let err = parse_uri(&uri).unwrap_err();
        assert!(err.to_string().contains("port out of range"), "{err}");
    }

    #[test]
    fn test_parse_subscription_uris_partial_success() {
        let vmess_json =
            r#"{"add":"example.com","port":"443","id":"550e8400-e29b-41d4-a716-446655440000"}"#;
        let vmess_uri = format!(
            "vmess://{}",
            base64::engine::general_purpose::STANDARD.encode(vmess_json)
        );

        let uris = vec![
            "vless://550e8400-e29b-41d4-a716-446655440000@host:443".to_string(),
            vmess_uri,
            "http://invalid".to_string(),
            "ss://malformed".to_string(),
            "trojan://pass@host:443".to_string(),
        ];

        let result = parse_subscription_uris(&uris);

        assert_eq!(result.nodes.len(), 3);
        assert_eq!(result.errors.len(), 2);

        assert!(result.nodes.iter().all(|n| n.enabled));

        let error_schemes: Vec<_> = result
            .errors
            .iter()
            .map(|(uri, _)| uri.split("://").next().unwrap())
            .collect();
        assert!(error_schemes.contains(&"http"));
        assert!(error_schemes.contains(&"ss"));
    }

    #[test]
    fn rejects_unknown_security_across_vless_vmess_and_trojan() {
        for sec in ["bogus", "xtls"] {
            let vless = format!(
                "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security={sec}"
            );
            assert!(parse_uri(&vless).is_err(), "vless security={sec}");

            let trojan = format!("trojan://pass@example.com:443?security={sec}");
            assert!(parse_uri(&trojan).is_err(), "trojan security={sec}");

            let vmess_json = serde_json::json!({
                "add": "example.com",
                "port": 443,
                "id": "550e8400-e29b-41d4-a716-446655440000",
                "tls": sec
            });
            let vmess = format!(
                "vmess://{}",
                base64::engine::general_purpose::STANDARD.encode(vmess_json.to_string())
            );
            assert!(parse_uri(&vmess).is_err(), "vmess tls={sec}");
        }

        let ProxyNode::Vless(cfg) =
            parse_uri("vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security=TLS")
                .unwrap()
        else {
            panic!("expected VLESS");
        };
        assert!(cfg.tls.is_some());
    }

    #[test]
    fn preserves_colons_in_trojan_password() {
        let ProxyNode::Trojan(cfg) =
            parse_uri("trojan://user:secret@example.com:443#node").unwrap()
        else {
            panic!("expected Trojan");
        };
        assert_eq!(cfg.password, "user:secret");

        let ProxyNode::Trojan(cfg) = parse_uri("trojan://:secret@example.com:443#node").unwrap()
        else {
            panic!("expected Trojan");
        };
        assert_eq!(cfg.password, ":secret");
    }

    #[test]
    fn filters_empty_optional_fields_and_parses_alter_id() {
        let ProxyNode::Vless(cfg) = parse_uri(
            "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security=tls&sni=&fp=&pbk=&sid=&spx=&flow=&encryption=",
        )
        .unwrap() else {
            panic!("expected VLESS");
        };
        assert!(cfg.flow.is_none());
        assert!(cfg.encryption.is_none());
        let tls = cfg.tls.unwrap();
        assert!(tls.server_name.is_none());
        assert!(tls.fingerprint.is_none());
        assert!(tls.public_key.is_none());
        assert!(tls.short_id.is_none());
        assert!(tls.spider_x.is_none());

        let vmess_json = r#"{"add":"example.com","port":"443","id":"550e8400-e29b-41d4-a716-446655440000","aid":"64","scy":"","ps":"","tls":"tls","sni":"","fp":""}"#;
        let uri = format!(
            "vmess://{}",
            base64::engine::general_purpose::STANDARD.encode(vmess_json)
        );
        let ProxyNode::Vmess(vm) = parse_uri(&uri).unwrap() else {
            panic!("expected VMess");
        };
        assert_eq!(vm.alter_id, 64);
        assert_eq!(vm.security, "auto");
        assert!(vm.remark.is_none());
        assert!(vm.tls.as_ref().unwrap().server_name.is_none());
        assert!(vm.tls.as_ref().unwrap().fingerprint.is_none());

        for bad_aid in [r#""-1""#, r#""abc""#, "4294967296"] {
            let bad = format!(
                r#"{{"add":"example.com","port":443,"id":"550e8400-e29b-41d4-a716-446655440000","aid":{bad_aid}}}"#
            );
            let uri = format!(
                "vmess://{}",
                base64::engine::general_purpose::STANDARD.encode(bad)
            );
            assert!(parse_uri(&uri).is_err(), "bad aid={bad_aid}");
        }
    }

    #[test]
    fn parse_uri_validates_nodes_and_ss_rejects_plugins() {
        assert!(parse_uri("vless://not-a-uuid@example.com:443").is_err());
        assert!(parse_uri("vless://550e8400-e29b-41d4-a716-446655440000@example.com:0").is_err());
        assert!(
            parse_uri(
                "vless://550e8400-e29b-41d4-a716-446655440000@example.com:443?security=tls&fp=bogus"
            )
            .is_err()
        );

        let userinfo = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("aes-256-gcm:pw");
        let with_plugin =
            format!("ss://{userinfo}@example.com:8388?plugin=obfs-local%3Bobfs%3Dhttp");
        assert!(parse_uri(&with_plugin).is_err());
    }
}
