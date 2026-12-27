use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "lowercase")]
pub enum ProxyNode {
    Vless(VlessConfig),
    Vmess(VmessConfig),
    Shadowsocks(ShadowsocksConfig),
    Trojan(TrojanConfig),
}

impl ProxyNode {
    #[must_use]
    pub fn remark(&self) -> Option<&str> {
        match self {
            Self::Vless(c) => c.remark.as_deref(),
            Self::Vmess(c) => c.remark.as_deref(),
            Self::Shadowsocks(c) => c.remark.as_deref(),
            Self::Trojan(c) => c.remark.as_deref(),
        }
    }

    #[must_use]
    pub fn address(&self) -> &str {
        match self {
            Self::Vless(c) => &c.address,
            Self::Vmess(c) => &c.address,
            Self::Shadowsocks(c) => &c.address,
            Self::Trojan(c) => &c.address,
        }
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        match self {
            Self::Vless(c) => c.port,
            Self::Vmess(c) => c.port,
            Self::Shadowsocks(c) => c.port,
            Self::Trojan(c) => c.port,
        }
    }

    #[must_use]
    pub fn protocol_name(&self) -> &'static str {
        match self {
            Self::Vless(_) => "vless",
            Self::Vmess(_) => "vmess",
            Self::Shadowsocks(_) => "shadowsocks",
            Self::Trojan(_) => "trojan",
        }
    }

    /// True when the node carries TLS settings that disable certificate
    /// verification. REALITY ignores `verify`, so it is excluded.
    #[must_use]
    pub fn tls_verify_disabled(&self) -> bool {
        self.tls().is_some_and(|tls| !tls.reality && !tls.verify)
    }

    pub fn validate(&self) -> Result<(), ProxyNodeValidationError> {
        let protocol = self.protocol_name();
        validate_common(protocol, self.address(), self.port())?;

        match self {
            Self::Vless(c) => {
                require_non_empty(protocol, "uuid", &c.uuid)?;
                if let Some(encryption) = c.encryption.as_deref() {
                    require_non_empty(protocol, "encryption", encryption)?;
                }
            }
            Self::Vmess(c) => {
                require_non_empty(protocol, "uuid", &c.uuid)?;
                require_non_empty(protocol, "security", &c.security)?;
            }
            Self::Shadowsocks(c) => {
                require_non_empty(protocol, "method", &c.method)?;
                require_non_empty(protocol, "password", &c.password)?;
            }
            Self::Trojan(c) => {
                require_non_empty(protocol, "password", &c.password)?;
            }
        }

        if let Some(tls) = self.tls().filter(|tls| tls.reality) {
            require_non_empty(
                protocol,
                "tls.public_key",
                tls.public_key.as_deref().unwrap_or(""),
            )?;
        }

        self.validate_control_chars()?;
        validate_address(protocol, self.address())?;
        match self {
            Self::Vless(c) => validate_uuid(protocol, &c.uuid)?,
            Self::Vmess(c) => validate_uuid(protocol, &c.uuid)?,
            Self::Shadowsocks(_) | Self::Trojan(_) => {}
        }
        if let Some(transport) = self.transport() {
            validate_transport_mode(protocol, transport)?;
        }
        if let Some(tls) = self.tls() {
            validate_tls(protocol, tls)?;
        }

        Ok(())
    }

    fn validate_control_chars(&self) -> Result<(), ProxyNodeValidationError> {
        let protocol = self.protocol_name();
        match self {
            Self::Vless(c) => {
                reject_control_chars(protocol, "address", &c.address)?;
                reject_control_chars(protocol, "uuid", &c.uuid)?;
                if let Some(encryption) = c.encryption.as_deref() {
                    reject_control_chars(protocol, "encryption", encryption)?;
                }
                if let Some(flow) = c.flow.as_deref() {
                    reject_control_chars(protocol, "flow", flow)?;
                }
                if let Some(remark) = c.remark.as_deref() {
                    reject_control_chars(protocol, "remark", remark)?;
                }
                validate_transport_controls(protocol, &c.transport)?;
            }
            Self::Vmess(c) => {
                reject_control_chars(protocol, "address", &c.address)?;
                reject_control_chars(protocol, "uuid", &c.uuid)?;
                reject_control_chars(protocol, "security", &c.security)?;
                if let Some(remark) = c.remark.as_deref() {
                    reject_control_chars(protocol, "remark", remark)?;
                }
                validate_transport_controls(protocol, &c.transport)?;
            }
            Self::Shadowsocks(c) => {
                reject_control_chars(protocol, "address", &c.address)?;
                reject_control_chars(protocol, "method", &c.method)?;
                reject_control_chars(protocol, "password", &c.password)?;
                if let Some(remark) = c.remark.as_deref() {
                    reject_control_chars(protocol, "remark", remark)?;
                }
            }
            Self::Trojan(c) => {
                reject_control_chars(protocol, "address", &c.address)?;
                reject_control_chars(protocol, "password", &c.password)?;
                if let Some(remark) = c.remark.as_deref() {
                    reject_control_chars(protocol, "remark", remark)?;
                }
                validate_transport_controls(protocol, &c.transport)?;
            }
        }

        if let Some(tls) = self.tls() {
            if let Some(server_name) = tls.server_name.as_deref() {
                reject_control_chars(protocol, "tls.server_name", server_name)?;
            }
            for alpn in &tls.alpn {
                reject_control_chars(protocol, "tls.alpn", alpn)?;
            }
            if let Some(fingerprint) = tls.fingerprint.as_deref() {
                reject_control_chars(protocol, "tls.fingerprint", fingerprint)?;
            }
            if let Some(public_key) = tls.public_key.as_deref() {
                reject_control_chars(protocol, "tls.public_key", public_key)?;
            }
            if let Some(short_id) = tls.short_id.as_deref() {
                reject_control_chars(protocol, "tls.short_id", short_id)?;
            }
            if let Some(spider_x) = tls.spider_x.as_deref() {
                reject_control_chars(protocol, "tls.spider_x", spider_x)?;
            }
        }

        Ok(())
    }

    fn tls(&self) -> Option<&TlsSettings> {
        match self {
            Self::Vless(c) => c.tls.as_ref(),
            Self::Vmess(c) => c.tls.as_ref(),
            Self::Shadowsocks(_) => None,
            Self::Trojan(c) => c.tls.as_ref(),
        }
    }

    fn transport(&self) -> Option<&TransportSettings> {
        match self {
            Self::Vless(c) => Some(&c.transport),
            Self::Vmess(c) => Some(&c.transport),
            Self::Shadowsocks(_) => None,
            Self::Trojan(c) => Some(&c.transport),
        }
    }
}

fn validate_common(
    protocol: &'static str,
    address: &str,
    port: u16,
) -> Result<(), ProxyNodeValidationError> {
    require_non_empty(protocol, "address", address)?;
    if address.starts_with('[') || address.ends_with(']') {
        return Err(ProxyNodeValidationError::BracketedAddress { protocol });
    }
    if port == 0 {
        return Err(ProxyNodeValidationError::InvalidPort {
            protocol,
            field: "port",
        });
    }
    Ok(())
}

fn validate_address(protocol: &'static str, address: &str) -> Result<(), ProxyNodeValidationError> {
    let forbidden = address
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '=' | '@' | ',' | '\\'));
    let invalid_colon = address.contains(':') && address.parse::<std::net::Ipv6Addr>().is_err();
    if address.len() > 253 || forbidden || invalid_colon {
        return Err(ProxyNodeValidationError::InvalidValue {
            protocol,
            field: "address",
            reason: "invalid address",
        });
    }
    Ok(())
}

fn validate_uuid(protocol: &'static str, value: &str) -> Result<(), ProxyNodeValidationError> {
    let bytes = value.as_bytes();
    let valid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    if !valid {
        return Err(ProxyNodeValidationError::InvalidValue {
            protocol,
            field: "uuid",
            reason: "must be a UUID",
        });
    }
    Ok(())
}

fn validate_transport_controls(
    protocol: &'static str,
    transport: &TransportSettings,
) -> Result<(), ProxyNodeValidationError> {
    match transport {
        TransportSettings::Tcp => {}
        TransportSettings::Ws(ws) => {
            reject_control_chars(protocol, "ws.path", &ws.path)?;
            if let Some(host) = ws.host.as_deref() {
                reject_control_chars(protocol, "ws.host", host)?;
            }
            for (key, value) in &ws.headers {
                reject_control_chars(protocol, "ws.headers", key)?;
                reject_control_chars(protocol, "ws.headers", value)?;
            }
        }
        TransportSettings::Grpc(grpc) => {
            reject_control_chars(protocol, "grpc.service_name", &grpc.service_name)?;
        }
        TransportSettings::H2(h2) => {
            for host in &h2.host {
                reject_control_chars(protocol, "h2.host", host)?;
            }
            reject_control_chars(protocol, "h2.path", &h2.path)?;
        }
        TransportSettings::Xhttp(xhttp) => {
            reject_control_chars(protocol, "xhttp.path", &xhttp.path)?;
            if let Some(host) = xhttp.host.as_deref() {
                reject_control_chars(protocol, "xhttp.host", host)?;
            }
        }
    }
    Ok(())
}

fn validate_transport_mode(
    protocol: &'static str,
    transport: &TransportSettings,
) -> Result<(), ProxyNodeValidationError> {
    if let TransportSettings::Xhttp(xhttp) = transport
        && !matches!(
            xhttp.mode.as_str(),
            "auto" | "packet-up" | "stream-up" | "stream-one"
        )
    {
        return Err(ProxyNodeValidationError::InvalidValue {
            protocol,
            field: "xhttp.mode",
            reason: "unknown mode",
        });
    }
    Ok(())
}

fn validate_tls(protocol: &'static str, tls: &TlsSettings) -> Result<(), ProxyNodeValidationError> {
    for token in &tls.alpn {
        if token.is_empty()
            || token.len() > 255
            || !token.is_ascii()
            || token.chars().any(char::is_whitespace)
        {
            return Err(ProxyNodeValidationError::InvalidValue {
                protocol,
                field: "tls.alpn",
                reason: "invalid ALPN",
            });
        }
    }
    if let Some(fingerprint) = tls.fingerprint.as_deref() {
        const KNOWN: [&str; 10] = [
            "chrome",
            "firefox",
            "safari",
            "ios",
            "android",
            "edge",
            "360",
            "qq",
            "random",
            "randomized",
        ];
        if !KNOWN
            .iter()
            .any(|known| fingerprint.eq_ignore_ascii_case(known))
        {
            return Err(ProxyNodeValidationError::InvalidValue {
                protocol,
                field: "tls.fingerprint",
                reason: "unknown fingerprint",
            });
        }
    }
    if let Some(short_id) = tls.short_id.as_deref()
        && !short_id.is_empty()
        && (short_id.len() > 16
            || !short_id.len().is_multiple_of(2)
            || !short_id.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(ProxyNodeValidationError::InvalidValue {
            protocol,
            field: "tls.short_id",
            reason: "invalid short_id",
        });
    }
    Ok(())
}

fn reject_control_chars(
    protocol: &'static str,
    field: &'static str,
    value: &str,
) -> Result<(), ProxyNodeValidationError> {
    if value.chars().any(char::is_control) {
        return Err(ProxyNodeValidationError::InvalidValue {
            protocol,
            field,
            reason: "control character",
        });
    }
    Ok(())
}

fn require_non_empty(
    protocol: &'static str,
    field: &'static str,
    value: &str,
) -> Result<(), ProxyNodeValidationError> {
    if value.trim().is_empty() {
        return Err(ProxyNodeValidationError::MissingField { protocol, field });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProxyNodeValidationError {
    #[error("{protocol} node requires non-empty field '{field}'")]
    MissingField {
        protocol: &'static str,
        field: &'static str,
    },
    #[error("{protocol} node requires a non-zero '{field}'")]
    InvalidPort {
        protocol: &'static str,
        field: &'static str,
    },
    #[error("{protocol} node address must be a bare host, not a bracketed IPv6 literal")]
    BracketedAddress { protocol: &'static str },
    #[error("invalid {field} for {protocol} node: {reason}")]
    InvalidValue {
        protocol: &'static str,
        field: &'static str,
        reason: &'static str,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct VlessConfig {
    pub address: String,
    pub port: u16,
    pub uuid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<String>,
    #[serde(default)]
    pub transport: TransportSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<TlsSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
}

impl std::fmt::Debug for VlessConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VlessConfig")
            .field("address", &self.address)
            .field("port", &self.port)
            .field("uuid", &"***")
            .field("encryption", &self.encryption)
            .field("flow", &self.flow)
            .field("transport", &self.transport)
            .field("tls", &self.tls)
            .field("remark", &self.remark)
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct VmessConfig {
    pub address: String,
    pub port: u16,
    pub uuid: String,
    #[serde(default)]
    pub alter_id: u32,
    #[serde(default = "default_vmess_security")]
    pub security: String,
    #[serde(default)]
    pub transport: TransportSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<TlsSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
}

impl std::fmt::Debug for VmessConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VmessConfig")
            .field("address", &self.address)
            .field("port", &self.port)
            .field("uuid", &"***")
            .field("alter_id", &self.alter_id)
            .field("security", &self.security)
            .field("transport", &self.transport)
            .field("tls", &self.tls)
            .field("remark", &self.remark)
            .finish()
    }
}

fn default_vmess_security() -> String {
    "auto".to_string()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowsocksConfig {
    pub address: String,
    pub port: u16,
    pub method: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
}

impl std::fmt::Debug for ShadowsocksConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShadowsocksConfig")
            .field("address", &self.address)
            .field("port", &self.port)
            .field("method", &self.method)
            .field("password", &"***")
            .field("remark", &self.remark)
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct TrojanConfig {
    pub address: String,
    pub port: u16,
    pub password: String,
    #[serde(default)]
    pub transport: TransportSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<TlsSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
}

impl std::fmt::Debug for TrojanConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrojanConfig")
            .field("address", &self.address)
            .field("port", &self.port)
            .field("password", &"***")
            .field("transport", &self.transport)
            .field("tls", &self.tls)
            .field("remark", &self.remark)
            .finish()
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TransportSettings {
    #[default]
    Tcp,
    Ws(WsSettings),
    Grpc(GrpcSettings),
    H2(H2Settings),
    Xhttp(XhttpSettings),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct WsSettings {
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default)]
    pub headers: std::collections::HashMap<String, String>,
}

impl std::fmt::Debug for WsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsSettings")
            .field("path", &self.path)
            .field("host", &self.host)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrpcSettings {
    pub service_name: String,
    #[serde(default)]
    pub multi_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct H2Settings {
    #[serde(default)]
    pub host: Vec<String>,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct XhttpSettings {
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default = "default_xhttp_mode")]
    pub mode: String,
}

fn default_xhttp_mode() -> String {
    "auto".to_string()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct TlsSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(default)]
    pub alpn: Vec<String>,
    #[serde(default = "default_true")]
    pub verify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub reality: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spider_x: Option<String>,
}

impl std::fmt::Debug for TlsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsSettings")
            .field("server_name", &self.server_name)
            .field("alpn", &self.alpn)
            .field("verify", &self.verify)
            .field("fingerprint", &self.fingerprint)
            .field("reality", &self.reality)
            .field("public_key", &self.public_key)
            .field("short_id", &self.short_id.as_ref().map(|_| "***"))
            .field("spider_x", &self.spider_x)
            .finish()
    }
}

impl Default for TlsSettings {
    fn default() -> Self {
        Self {
            server_name: None,
            alpn: Vec::new(),
            verify: true,
            fingerprint: None,
            reality: false,
            public_key: None,
            short_id: None,
            spider_x: None,
        }
    }
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_vless() -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: "example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some("none".into()),
            flow: Some("xtls-rprx-vision".into()),
            transport: TransportSettings::Ws(WsSettings {
                path: "/ws".into(),
                host: Some("example.com".into()),
                headers: Default::default(),
            }),
            tls: Some(TlsSettings {
                server_name: Some("example.com".into()),
                alpn: vec!["h2".into()],
                ..Default::default()
            }),
            remark: Some("Test VLESS".into()),
        })
    }

    fn sample_vmess() -> ProxyNode {
        ProxyNode::Vmess(VmessConfig {
            address: "vmess.example.com".into(),
            port: 8443,
            uuid: "123e4567-e89b-12d3-a456-426614174000".into(),
            alter_id: 0,
            security: "auto".into(),
            transport: TransportSettings::Tcp,
            tls: None,
            remark: Some("Test VMess".into()),
        })
    }

    fn sample_ss() -> ProxyNode {
        ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "ss.example.com".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: "secret".into(),
            remark: Some("Test SS".into()),
        })
    }

    fn sample_trojan() -> ProxyNode {
        ProxyNode::Trojan(TrojanConfig {
            address: "trojan.example.com".into(),
            port: 443,
            password: "trojan-pass".into(),
            transport: TransportSettings::Tcp,
            tls: Some(TlsSettings {
                server_name: Some("trojan.example.com".into()),
                ..Default::default()
            }),
            remark: Some("Test Trojan".into()),
        })
    }

    #[test]
    fn test_validate_rejects_bracketed_ipv6_address() {
        let mut node = sample_vless();
        if let ProxyNode::Vless(cfg) = &mut node {
            cfg.address = "[2001:db8::1]".into();
        }
        assert!(matches!(
            node.validate().unwrap_err(),
            ProxyNodeValidationError::BracketedAddress { .. }
        ));

        if let ProxyNode::Vless(cfg) = &mut node {
            cfg.address = "2001:db8::1".into();
        }
        assert!(node.validate().is_ok());
    }

    #[test]
    fn test_vless_serialization_roundtrip() {
        let node = sample_vless();
        let json = serde_json::to_string(&node).unwrap();
        let deserialized: ProxyNode = serde_json::from_str(&json).unwrap();
        assert_eq!(node, deserialized);
    }

    #[test]
    fn test_vmess_serialization_roundtrip() {
        let node = sample_vmess();
        let json = serde_json::to_string(&node).unwrap();
        let deserialized: ProxyNode = serde_json::from_str(&json).unwrap();
        assert_eq!(node, deserialized);
    }

    #[test]
    fn test_shadowsocks_serialization_roundtrip() {
        let node = sample_ss();
        let json = serde_json::to_string(&node).unwrap();
        let deserialized: ProxyNode = serde_json::from_str(&json).unwrap();
        assert_eq!(node, deserialized);
    }

    #[test]
    fn test_trojan_serialization_roundtrip() {
        let node = sample_trojan();
        let json = serde_json::to_string(&node).unwrap();
        let deserialized: ProxyNode = serde_json::from_str(&json).unwrap();
        assert_eq!(node, deserialized);
    }

    #[test]
    fn test_proxy_node_accessors() {
        let node = sample_vless();
        assert_eq!(node.remark(), Some("Test VLESS"));
        assert_eq!(node.address(), "example.com");
        assert_eq!(node.port(), 443);
    }

    #[test]
    fn test_tagged_serialization() {
        let node = sample_ss();
        let json = serde_json::to_string(&node).unwrap();
        assert!(json.contains(r#""protocol":"shadowsocks""#));
    }

    #[test]
    fn test_default_transport() {
        assert_eq!(TransportSettings::default(), TransportSettings::Tcp);
    }

    #[test]
    fn test_xhttp_transport_roundtrip() {
        let node = ProxyNode::Vless(VlessConfig {
            address: "xhttp.example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some("none".into()),
            flow: None,
            transport: TransportSettings::Xhttp(XhttpSettings {
                path: "/xhttp".into(),
                host: Some("xhttp.example.com".into()),
                mode: "stream-one".into(),
            }),
            tls: Some(TlsSettings {
                server_name: Some("xhttp.example.com".into()),
                reality: true,
                public_key: Some("pbk".into()),
                ..Default::default()
            }),
            remark: Some("XHTTP".into()),
        });

        let json = serde_json::to_string(&node).unwrap();
        let deserialized: ProxyNode = serde_json::from_str(&json).unwrap();
        assert_eq!(node, deserialized);
    }

    #[test]
    fn test_xhttp_settings_mode_defaults_to_auto() {
        let json = r#"{"type":"xhttp","path":"/x"}"#;
        let transport: TransportSettings = serde_json::from_str(json).unwrap();
        assert_eq!(
            transport,
            TransportSettings::Xhttp(XhttpSettings {
                path: "/x".into(),
                host: None,
                mode: "auto".into(),
            })
        );
    }

    #[test]
    fn test_validate_rejects_empty_required_fields() {
        let node = ProxyNode::Trojan(TrojanConfig {
            address: "example.com".into(),
            port: 443,
            password: String::new(),
            transport: TransportSettings::Tcp,
            tls: None,
            remark: None,
        });

        assert_eq!(
            node.validate(),
            Err(ProxyNodeValidationError::MissingField {
                protocol: "trojan",
                field: "password",
            })
        );
    }

    #[test]
    fn test_validate_rejects_empty_address() {
        let node = ProxyNode::Shadowsocks(ShadowsocksConfig {
            address: "   ".into(),
            port: 8388,
            method: "aes-256-gcm".into(),
            password: "secret".into(),
            remark: None,
        });

        assert_eq!(
            node.validate(),
            Err(ProxyNodeValidationError::MissingField {
                protocol: "shadowsocks",
                field: "address",
            })
        );
    }

    #[test]
    fn test_validate_rejects_zero_port() {
        let node = ProxyNode::Vmess(VmessConfig {
            address: "example.com".into(),
            port: 0,
            uuid: "123e4567-e89b-12d3-a456-426614174000".into(),
            alter_id: 0,
            security: "auto".into(),
            transport: TransportSettings::Tcp,
            tls: None,
            remark: None,
        });

        assert_eq!(
            node.validate(),
            Err(ProxyNodeValidationError::InvalidPort {
                protocol: "vmess",
                field: "port",
            })
        );
    }

    #[test]
    fn test_debug_redacts_vless_uuid() {
        let debug = format!("{:?}", sample_vless());
        assert!(debug.contains("***"), "missing redaction: {debug}");
        assert!(
            !debug.contains("550e8400-e29b-41d4-a716-446655440000"),
            "uuid leaked: {debug}"
        );
    }

    #[test]
    fn test_debug_redacts_vmess_uuid() {
        let debug = format!("{:?}", sample_vmess());
        assert!(debug.contains("***"), "missing redaction: {debug}");
        assert!(
            !debug.contains("123e4567-e89b-12d3-a456-426614174000"),
            "uuid leaked: {debug}"
        );
    }

    #[test]
    fn debug_hides_header_values_and_short_id() {
        use std::collections::HashMap;

        let ws = |secret: &str| {
            TransportSettings::Ws(WsSettings {
                path: "/ws".into(),
                host: Some("example.com".into()),
                headers: HashMap::from([("X-Auth".to_string(), secret.to_string())]),
            })
        };
        let tls = |server_name: &str| {
            Some(TlsSettings {
                server_name: Some(server_name.into()),
                short_id: Some("ab12".into()),
                ..Default::default()
            })
        };
        let nodes = [
            ProxyNode::Vless(VlessConfig {
                address: "vless.example.com".into(),
                port: 443,
                uuid: "vless-secret".into(),
                encryption: Some("none".into()),
                flow: None,
                transport: ws("header-secret"),
                tls: tls("vless.example.com"),
                remark: None,
            }),
            ProxyNode::Vmess(VmessConfig {
                address: "vmess.example.com".into(),
                port: 443,
                uuid: "vmess-secret".into(),
                alter_id: 0,
                security: "auto".into(),
                transport: ws("header-secret"),
                tls: tls("vmess.example.com"),
                remark: None,
            }),
            ProxyNode::Shadowsocks(ShadowsocksConfig {
                address: "ss.example.com".into(),
                port: 8388,
                method: "aes-256-gcm".into(),
                password: "ss-secret".into(),
                remark: None,
            }),
            ProxyNode::Trojan(TrojanConfig {
                address: "trojan.example.com".into(),
                port: 443,
                password: "trojan-secret".into(),
                transport: ws("header-secret"),
                tls: tls("trojan.example.com"),
                remark: None,
            }),
        ];

        for node in &nodes {
            let debug = format!("{node:?}");
            for secret in [
                "vless-secret",
                "vmess-secret",
                "ss-secret",
                "trojan-secret",
                "header-secret",
                "ab12",
            ] {
                assert!(!debug.contains(secret), "secret {secret} leaked: {debug}");
            }
            if !matches!(node, ProxyNode::Shadowsocks(_)) {
                assert!(debug.contains("X-Auth"), "header key missing: {debug}");
            }
        }
    }

    #[test]
    fn validate_rejects_backend_breaking_values() {
        type Mutation = Box<dyn Fn(&mut ProxyNode)>;
        let long_address = format!("{}.example.com", "a".repeat(245));
        let long_alpn = "a".repeat(256);
        let cases: Vec<(&str, Mutation, &str)> = vec![
            (
                "ws.host control",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.transport = TransportSettings::Ws(WsSettings {
                            path: "/ws".into(),
                            host: Some("a\r\nb".into()),
                            headers: Default::default(),
                        });
                    }
                }),
                "control character",
            ),
            (
                "address control",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.address = "a\0b".into();
                    }
                }),
                "control character",
            ),
            (
                "address forbidden char",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.address = "a/b.example.com".into();
                    }
                }),
                "invalid address",
            ),
            (
                "address too long",
                Box::new({
                    let value = long_address;
                    move |node| {
                        if let ProxyNode::Vless(cfg) = node {
                            cfg.address = value.clone();
                        }
                    }
                }),
                "invalid address",
            ),
            (
                "uuid shape",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.uuid = "not-a-uuid".into();
                    }
                }),
                "must be a UUID",
            ),
            (
                "alpn empty",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.tls.as_mut().unwrap().alpn = vec![String::new()];
                    }
                }),
                "invalid ALPN",
            ),
            (
                "alpn too long",
                Box::new({
                    let value = long_alpn;
                    move |node| {
                        if let ProxyNode::Vless(cfg) = node {
                            cfg.tls.as_mut().unwrap().alpn = vec![value.clone()];
                        }
                    }
                }),
                "invalid ALPN",
            ),
            (
                "xhttp mode",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.transport = TransportSettings::Xhttp(XhttpSettings {
                            path: "/x".into(),
                            host: None,
                            mode: "magic".into(),
                        });
                    }
                }),
                "unknown mode",
            ),
            (
                "fingerprint",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.tls.as_mut().unwrap().fingerprint = Some("netscape".into());
                    }
                }),
                "unknown fingerprint",
            ),
            (
                "short_id",
                Box::new(|node| {
                    if let ProxyNode::Vless(cfg) = node {
                        cfg.tls.as_mut().unwrap().short_id = Some("abc".into());
                    }
                }),
                "invalid short_id",
            ),
        ];

        for (label, mutate, reason) in cases {
            let mut node = sample_vless();
            mutate(&mut node);
            assert!(
                matches!(
                    node.validate(),
                    Err(ProxyNodeValidationError::InvalidValue { reason: got, .. }) if got == reason
                ),
                "case={label} result={:?}",
                node.validate()
            );
        }

        let mut node = sample_vless();
        if let ProxyNode::Vless(cfg) = &mut node {
            cfg.tls.as_mut().unwrap().short_id = Some(String::new());
        }
        assert!(node.validate().is_ok());
    }

    #[test]
    fn test_validate_rejects_reality_without_public_key() {
        let node = ProxyNode::Vless(VlessConfig {
            address: "example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some("none".into()),
            flow: None,
            transport: TransportSettings::Tcp,
            tls: Some(TlsSettings {
                reality: true,
                ..Default::default()
            }),
            remark: None,
        });

        assert_eq!(
            node.validate(),
            Err(ProxyNodeValidationError::MissingField {
                protocol: "vless",
                field: "tls.public_key",
            })
        );
    }

    #[test]
    fn test_validate_rejects_empty_vless_encryption_and_host_port() {
        let empty_enc = ProxyNode::Vless(VlessConfig {
            address: "example.com".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some(String::new()),
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: None,
        });
        assert_eq!(
            empty_enc.validate(),
            Err(ProxyNodeValidationError::MissingField {
                protocol: "vless",
                field: "encryption",
            })
        );

        let host_port = ProxyNode::Vless(VlessConfig {
            address: "example.com:443".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some("none".into()),
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: None,
        });
        assert_eq!(
            host_port.validate(),
            Err(ProxyNodeValidationError::InvalidValue {
                protocol: "vless",
                field: "address",
                reason: "invalid address",
            })
        );

        let ipv6 = ProxyNode::Vless(VlessConfig {
            address: "2001:db8::1".into(),
            port: 443,
            uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
            encryption: Some("none".into()),
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: None,
        });
        assert_eq!(ipv6.validate(), Ok(()));
    }
}
