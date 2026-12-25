use serde_json::Value;

pub const REDACTED_CREDENTIAL: &str = "********";
const REDACTED: &str = REDACTED_CREDENTIAL;

const SAFE_HEADERS: &[&str] = &[
    "host",
    "user-agent",
    "content-type",
    "accept",
    "accept-encoding",
    "connection",
];

pub fn redact_json(raw: &str) -> Option<String> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let redacted = redact_value(value);
    serde_json::to_string_pretty(&redacted).ok()
}

/// Literal values that `redact_json` masks in `raw`, longest first, for
/// removing secrets from backend diagnostics. `None` when `raw` is not JSON.
pub fn secret_values(raw: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let mut collected = Vec::new();
    collect_secret_values(&value, &mut collected);
    let mut values = Vec::with_capacity(collected.len());
    for secret in collected {
        push_secret_variants(&secret, &mut values);
    }
    values.retain(|value| !value.is_empty());
    values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    values.dedup();
    Some(values)
}

fn push_secret_variants(secret: &str, out: &mut Vec<String>) {
    push_value_variants(secret, out);
    if let Some(token) = bearer_token(secret) {
        push_value_variants(token, out);
    }
}

fn push_value_variants(value: &str, out: &mut Vec<String>) {
    push_json_variants(value, out);
    if is_case_normalizable_id(value) {
        let lower = value.to_ascii_lowercase();
        if lower != value {
            push_json_variants(&lower, out);
        }
    }
}

fn push_json_variants(value: &str, out: &mut Vec<String>) {
    if value.is_empty() {
        return;
    }
    out.push(value.to_owned());
    if let Ok(encoded) = serde_json::to_string(value) {
        let escaped = &encoded[1..encoded.len() - 1];
        if escaped != value {
            out.push(escaped.to_owned());
        }
    }
}

fn bearer_token(value: &str) -> Option<&str> {
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    (!token.is_empty()).then_some(token)
}

fn is_case_normalizable_id(value: &str) -> bool {
    if value.len() >= 2 && value.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    let mut parts = value.split('-');
    let uuid_shape = matches!(
        (
            parts.next().map(str::len),
            parts.next().map(str::len),
            parts.next().map(str::len),
            parts.next().map(str::len),
            parts.next().map(str::len),
            parts.next(),
        ),
        (Some(8), Some(4), Some(4), Some(4), Some(12), None)
    );
    uuid_shape && value.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn collect_secret_values(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => collect_object_secrets(map, out),
        Value::Array(items) => {
            for item in items {
                collect_secret_values(item, out);
            }
        }
        _ => {}
    }
}

fn collect_object_secrets(map: &serde_json::Map<String, Value>, out: &mut Vec<String>) {
    for (key, child) in map {
        let normalized = key.to_ascii_lowercase();
        if is_sensitive_key(&normalized) {
            collect_strings(child, out);
        } else if is_header_map_key(&normalized) {
            collect_header_secrets(child, out);
        } else if matches!(normalized.as_str(), "server" | "servers" | "address") {
            collect_address_secrets(child, out);
        } else {
            collect_secret_values(child, out);
        }
    }
}

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) if !text.is_empty() => out.push(text.clone()),
        Value::Array(items) => {
            for item in items {
                collect_strings(item, out);
            }
        }
        Value::Object(map) => {
            for child in map.values() {
                collect_strings(child, out);
            }
        }
        _ => {}
    }
}

fn collect_header_secrets(value: &Value, out: &mut Vec<String>) {
    let Value::Object(map) = value else {
        collect_strings(value, out);
        return;
    };
    for (key, child) in map {
        let normalized = key.to_ascii_lowercase();
        if SAFE_HEADERS.contains(&normalized.as_str()) && child.is_string() {
            continue;
        }
        collect_strings(child, out);
    }
}

fn collect_address_secrets(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(address) => collect_address_string_secrets(address, out),
        Value::Object(map) => collect_object_secrets(map, out),
        Value::Array(items) => {
            for item in items {
                collect_address_secrets(item, out);
            }
        }
        _ => {}
    }
}

fn collect_address_string_secrets(address: &str, out: &mut Vec<String>) {
    let Ok(url) = url::Url::parse(address) else {
        return;
    };
    let has_userinfo = !url.username().is_empty() || url.password().is_some();
    let default_path = matches!(url.path(), "" | "/" | "/dns-query");
    let has_query = url.query().is_some();
    let has_fragment = url.fragment().is_some();
    if default_path && !has_query && !has_fragment && !has_userinfo {
        return;
    }
    let Some((_, rest)) = address.split_once("://") else {
        return;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let after_authority = &rest[authority_end..];
    if has_userinfo
        && let Some((userinfo, _)) = authority.rsplit_once('@')
        && !userinfo.is_empty()
    {
        out.push(format!("{userinfo}@"));
        out.push(userinfo.to_owned());
        if let Some((_, password)) = userinfo.split_once(':')
            && !password.is_empty()
        {
            out.push(password.to_owned());
        }
    }
    let path_end = after_authority
        .find(['?', '#'])
        .unwrap_or(after_authority.len());
    let raw_path = &after_authority[..path_end];
    if !default_path && !raw_path.is_empty() {
        out.push(raw_path.to_owned());
    }
    let after_path = &after_authority[path_end..];
    if has_query
        && let Some(query) = after_path
            .strip_prefix('?')
            .map(|rest| rest.split('#').next().unwrap_or(rest))
        && !query.is_empty()
    {
        out.push(query.to_owned());
        for pair in query.split('&') {
            if let Some((_, value)) = pair.split_once('=')
                && !value.is_empty()
            {
                out.push(value.to_owned());
            }
        }
    }
    if has_fragment
        && let Some((_, fragment)) = after_path.split_once('#')
        && !fragment.is_empty()
    {
        out.push(fragment.to_owned());
    }
}

fn redact_value(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, child)| {
                    let normalized = key.to_ascii_lowercase();
                    if is_sensitive_key(&normalized) {
                        (key, Value::String(REDACTED.to_owned()))
                    } else if is_header_map_key(&normalized) {
                        (key, redact_headers(child))
                    } else if matches!(normalized.as_str(), "server" | "servers" | "address") {
                        (key, redact_address_value(child))
                    } else {
                        (key, redact_value(child))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_value).collect()),
        other => other,
    }
}

fn is_sensitive_key(normalized: &str) -> bool {
    let compact: String = normalized
        .chars()
        .filter(|c| !matches!(c, '_' | '-'))
        .collect();
    if matches!(
        compact.as_str(),
        "id" | "uuid" | "pass" | "credential" | "credentials"
    ) {
        return true;
    }
    [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "apikey",
        "privatekey",
        "authorization",
        "cookie",
        "auth",
        "psk",
        "shortid",
    ]
    .iter()
    .any(|alias| compact.ends_with(alias))
}

fn is_header_map_key(normalized: &str) -> bool {
    normalized.ends_with("header") || normalized.ends_with("headers")
}

fn redact_headers(value: Value) -> Value {
    let Value::Object(map) = value else {
        return Value::String(REDACTED.to_owned());
    };
    Value::Object(
        map.into_iter()
            .map(|(key, child)| {
                let normalized = key.to_ascii_lowercase();
                if SAFE_HEADERS.contains(&normalized.as_str()) && child.is_string() {
                    (key, child)
                } else {
                    (key, Value::String(REDACTED.to_owned()))
                }
            })
            .collect(),
    )
}

/// Masks credentials, non-default path, query, and fragment in server URLs
/// while keeping normal addresses and the host visible.
fn redact_address_value(value: Value) -> Value {
    match value {
        Value::String(address) => Value::String(redact_address_string(&address)),
        Value::Object(map) => redact_value(Value::Object(map)),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_address_value).collect()),
        other => other,
    }
}

fn redact_address_string(address: &str) -> String {
    let Ok(mut url) = url::Url::parse(address) else {
        return address.to_owned();
    };
    let has_userinfo = !url.username().is_empty() || url.password().is_some();
    let default_path = matches!(url.path(), "" | "/" | "/dns-query");
    let has_query = url.query().is_some();
    let has_fragment = url.fragment().is_some();
    if default_path && !has_query && !has_fragment && !has_userinfo {
        return address.to_owned();
    }
    if has_userinfo {
        url.set_password(None).ok();
        url.set_username("").ok();
    }
    if !default_path {
        url.set_path(&format!("/{REDACTED}"));
    }
    if has_query {
        url.set_query(None);
    }
    if has_fragment {
        url.set_fragment(None);
    }
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_json_returns_none() {
        assert!(redact_json("not json").is_none());
    }

    #[test]
    fn secret_values_is_none_for_invalid_json() {
        assert!(secret_values("not json").is_none());
    }

    #[test]
    fn secret_values_reuses_redaction_policy() {
        let raw = r#"{
            "password": "pass-secret",
            "realitySettings": {"shortId": "sid-secret", "publicKey": "public-key"},
            "transport": {
                "headers": {
                    "Host": "host.example",
                    "Authorization": "Bearer header-secret",
                    "X-Custom": {"value": "nested-header-secret"}
                },
                "requestHeaders": "raw-header-secret"
            },
            "dns": {"servers": [
                "https://user:url-pass@doh.example/private?token=query-secret#frag-secret",
                "https://dns.example/dns-query",
                "1.1.1.1"
            ]}
        }"#;
        let values = secret_values(raw).unwrap();
        for secret in [
            "pass-secret",
            "sid-secret",
            "Bearer header-secret",
            "header-secret",
            "nested-header-secret",
            "raw-header-secret",
            "user:url-pass@",
            "user:url-pass",
            "url-pass",
            "/private",
            "token=query-secret",
            "query-secret",
            "frag-secret",
        ] {
            assert!(
                values.iter().any(|value| value == secret),
                "{secret} missing: {values:?}"
            );
        }
        for kept in [
            "public-key",
            "host.example",
            "https://dns.example/dns-query",
            "1.1.1.1",
        ] {
            assert!(
                values.iter().all(|value| value != kept),
                "{kept} must stay readable: {values:?}"
            );
        }
    }

    #[test]
    fn secret_values_includes_escaped_normalized_and_bare_variants() {
        let raw = r#"{
            "id": "550E8400-E29B-41D4-A716-446655440000",
            "shortId": "A1B2C3D4",
            "password": "q\"uote\\back\u0007ctrl",
            "headers": {"Authorization": "Bearer token-abc"}
        }"#;
        let values = secret_values(raw).unwrap();
        for secret in [
            "q\"uote\\back\u{7}ctrl",
            "q\\\"uote\\\\back\\u0007ctrl",
            "550E8400-E29B-41D4-A716-446655440000",
            "550e8400-e29b-41d4-a716-446655440000",
            "A1B2C3D4",
            "a1b2c3d4",
            "Bearer token-abc",
            "token-abc",
        ] {
            assert!(
                values.iter().any(|value| value == secret),
                "{secret} missing: {values:?}"
            );
        }
    }

    #[test]
    fn v2ray_reality_shape_is_redacted() {
        let raw = r#"{
            "outbounds": [{
                "protocol": "vless",
                "settings": {
                    "vnext": [{
                        "users": [{
                            "id": "550e8400-e29b-41d4-a716-446655440000",
                            "encryption": "none",
                            "flow": "xtls-rprx-vision"
                        }]
                    }]
                },
                "streamSettings": {
                    "security": "reality",
                    "realitySettings": {
                        "publicKey": "keep-me",
                        "shortId": "secret-sid",
                        "spiderX": "keep-spider"
                    }
                }
            }]
        }"#;
        let out = redact_json(raw).unwrap();
        assert!(out.contains(REDACTED));
        assert!(!out.contains("550e8400"));
        assert!(out.contains("keep-me"));
        assert!(!out.contains("secret-sid"));
        assert!(out.contains("keep-spider"));
    }

    #[test]
    fn xray_reality_shape_is_redacted() {
        let raw = r#"{
            "outbounds": [{
                "protocol": "vless",
                "settings": {
                    "vnext": [{
                        "users": [{
                            "id": "xray-id-123",
                            "encryption": "none"
                        }]
                    }]
                },
                "streamSettings": {
                    "security": "reality",
                    "realitySettings": {
                        "publicKey": "xray-pbk",
                        "shortId": "xray-sid"
                    }
                }
            }]
        }"#;
        let out = redact_json(raw).unwrap();
        assert!(out.contains(REDACTED));
        assert!(!out.contains("xray-id-123"));
        assert!(out.contains("xray-pbk"));
        assert!(!out.contains("xray-sid"));
    }

    #[test]
    fn singbox_reality_shape_is_redacted() {
        let raw = r#"{
            "outbounds": [{
                "type": "vless",
                "uuid": "sing-uuid",
                "password": "sing-pass",
                "tls": {
                    "reality": {
                        "enabled": true,
                        "public_key": "sing-pbk",
                        "short_id": "sing-sid"
                    }
                }
            }]
        }"#;
        let out = redact_json(raw).unwrap();
        assert!(out.contains(REDACTED));
        assert!(!out.contains("sing-uuid"));
        assert!(!out.contains("sing-pass"));
        assert!(out.contains("sing-pbk"));
        assert!(!out.contains("sing-sid"));
    }

    #[test]
    fn sensitive_headers_are_redacted() {
        let raw = r#"{
            "outbounds": [{
                "transport": {
                    "headers": {
                        "Authorization": "Bearer secret-token",
                        "proxy-authorization": "Basic c2VjcmV0",
                        "Cookie": "session=abc",
                        "set-cookie": "sid=def",
                        "X-Api-Key": "api-key-value",
                        "Host": "edge.example.com"
                    }
                }
            }]
        }"#;
        let out = redact_json(raw).unwrap();
        for secret in [
            "Bearer secret-token",
            "Basic c2VjcmV0",
            "session=abc",
            "sid=def",
            "api-key-value",
        ] {
            assert!(!out.contains(secret), "secret kept: {secret}");
        }
        assert!(out.contains(REDACTED));
        assert!(out.contains("edge.example.com"));
    }

    #[test]
    fn tokenized_dns_urls_are_redacted_but_host_and_public_key_stay() {
        let raw = r#"{
            "dns": {
                "servers": [
                    {"tag": "doh", "address": "https://dns.example.com/secret-token?key=abc"},
                    {"tag": "h3", "address": "h3://dns.example.net/private/resolve?token=xyz"},
                    {"tag": "plain", "address": "https://dns.example.org/dns-query"},
                    {"tag": "udp", "address": "1.1.1.1"}
                ]
            },
            "outbounds": [{
                "tls": {"reality": {"public_key": "keep-public-key", "password": "drop-me"}}
            }]
        }"#;
        let out = redact_json(raw).unwrap();
        assert!(!out.contains("secret-token"));
        assert!(!out.contains("key=abc"));
        assert!(!out.contains("private/resolve"));
        assert!(!out.contains("token=xyz"));
        assert!(!out.contains("drop-me"));
        assert!(out.contains("dns.example.com"));
        assert!(out.contains("dns.example.net"));
        assert!(out.contains("https://dns.example.org/dns-query"));
        assert!(out.contains("1.1.1.1"));
        assert!(out.contains("keep-public-key"));
    }

    #[test]
    fn redacts_mixed_case_and_new_keys() {
        let raw = r#"{"Secret":"s","API_KEY":"k","auth":"a","Id":"u"}"#;
        let out = redact_json(raw).unwrap();
        for secret in ["\"s\"", "\"k\"", "\"a\"", "\"u\""] {
            assert!(!out.contains(secret), "secret kept: {secret}");
        }
        assert_eq!(out.matches(REDACTED).count(), 4, "{out}");
    }

    #[test]
    fn redacts_headers_outside_allowlist() {
        let raw = r#"{"headers":{"Host":"h","X-Custom":"v"}}"#;
        let out = redact_json(raw).unwrap();
        assert!(out.contains("\"Host\": \"h\""), "{out}");
        assert!(!out.contains("\"v\""), "{out}");
        assert!(out.contains(REDACTED), "{out}");
    }

    #[test]
    fn redacts_headers_under_any_key_casing() {
        let raw = r#"{"Headers":{"Host":"h","X-Custom":"v"}}"#;
        let out = redact_json(raw).unwrap();
        assert!(out.contains("\"Host\": \"h\""), "{out}");
        assert!(!out.contains("\"v\""), "{out}");
    }

    #[test]
    fn strips_doh_userinfo() {
        let raw = r#"{"address":"https://u:p@doh.example/dns-query"}"#;
        let out = redact_json(raw).unwrap();
        assert!(out.contains("https://doh.example/dns-query"), "{out}");
        assert!(!out.contains("u:p"), "{out}");
    }

    #[test]
    fn nested_objects_and_arrays_are_redacted_recursively() {
        let raw = r#"{
            "users": [
                {"id": "outer-id", "nested": {"password": "deep-pass", "uuid": "deep-uuid"}},
                [{"shortId": "array-shortid", "short_id": "array_short_id"}]
            ],
            "public_key": "top-pbk",
            "publicKey": "top-Pbk"
        }"#;
        let out = redact_json(raw).unwrap();
        assert!(!out.contains("outer-id"));
        assert!(!out.contains("deep-pass"));
        assert!(!out.contains("deep-uuid"));
        assert!(!out.contains("array-shortid"));
        assert!(!out.contains("array_short_id"));
        assert!(out.contains("top-pbk"));
        assert!(out.contains("top-Pbk"));
    }

    #[test]
    fn redacts_header_suffix_maps_and_non_object_headers() {
        let raw = r#"{
            "Header": {"Host": "h1", "X-Custom": "v1"},
            "requestHeaders": {"Authorization": "Bearer req"},
            "Response_Headers": {"Set-Cookie": "sid=resp"},
            "headers": "raw-header-secret",
            "x-header": ["raw-array-secret"]
        }"#;
        let out = redact_json(raw).unwrap();
        assert!(out.contains("\"Host\": \"h1\""), "{out}");
        for secret in [
            "v1",
            "Bearer req",
            "sid=resp",
            "raw-header-secret",
            "raw-array-secret",
        ] {
            assert!(!out.contains(secret), "secret kept: {secret}");
        }
    }

    #[test]
    fn redacts_nested_secrets_under_safe_headers_and_server_address() {
        let raw = r#"{
            "headers": {
                "Host": {"password": "nested-header-pass"},
                "User-Agent": ["nested-header-agent"]
            },
            "Server": {
                "address": "https://u:p@dns.example/private?q=1#frag",
                "password": "nested-server-pass"
            },
            "address": [
                {"Authorization": "Bearer nested-array-token"},
                "https://u2:p2@dns2.example/dns-query"
            ]
        }"#;
        let out = redact_json(raw).unwrap();
        for secret in [
            "nested-header-pass",
            "nested-header-agent",
            "nested-server-pass",
            "u:p@",
            "private",
            "q=1",
            "frag",
            "Bearer nested-array-token",
            "u2:p2@",
        ] {
            assert!(!out.contains(secret), "secret kept: {secret}");
        }
        assert!(out.contains("dns.example"), "{out}");
        assert!(out.contains("dns2.example"), "{out}");
    }

    #[test]
    fn redacts_credential_aliases_and_server_address_casing() {
        let raw = r#"{
            "Authorization": "Bearer auth-secret",
            "Cookie": "session=cookie-secret",
            "private_key": "private-key-secret",
            "passwd": "passwd-secret",
            "psk": "psk-secret",
            "X-Api-Key": "api-key-secret",
            "Server": "tls://u:p@dns.example/private?token=1#frag",
            "Address": "http://u2:p2@dns2.example/custom?key=2#frag2",
            "public_key": "keep-public-key"
        }"#;
        let out = redact_json(raw).unwrap();
        for secret in [
            "Bearer auth-secret",
            "session=cookie-secret",
            "private-key-secret",
            "passwd-secret",
            "psk-secret",
            "api-key-secret",
            "u:p@",
            "token=1",
            "/private",
            "frag",
            "u2:p2@",
            "key=2",
            "custom",
            "frag2",
        ] {
            assert!(!out.contains(secret), "secret kept: {secret}");
        }
        assert!(out.contains("dns.example"), "{out}");
        assert!(out.contains("dns2.example"), "{out}");
        assert!(out.contains("keep-public-key"), "{out}");
    }

    #[test]
    fn redacts_servers_array_addresses_and_nested_objects() {
        let raw = r#"{
            "dns": {
                "servers": [
                    "https://user:pass@doh.example/private/resolve?token=abc#frag",
                    "1.1.1.1",
                    "dns.example.com",
                    {
                        "tag": "nested",
                        "address": "https://nested.example/secret?k=v",
                        "password": "nested-pass",
                        "port": 443
                    },
                    [{"address": "tls://u2:p2@tls.example/private#f2"}]
                ]
            }
        }"#;
        let out = redact_json(raw).unwrap();
        for secret in [
            "user:pass@",
            "private/resolve",
            "token=abc",
            "frag",
            "nested-pass",
            "/secret",
            "k=v",
            "u2:p2@",
            "f2",
        ] {
            assert!(!out.contains(secret), "secret kept: {secret}\n{out}");
        }
        for visible in [
            "doh.example",
            "1.1.1.1",
            "dns.example.com",
            "nested.example",
            "tls.example",
        ] {
            assert!(out.contains(visible), "host lost: {visible}\n{out}");
        }
    }

    #[test]
    fn redacts_url_components_across_schemes_and_preserves_normal_addresses() {
        let raw = r#"{
            "items": [
                {"address": "http://u:p@dns.example/custom?token=1#frag1"},
                {"address": "tls://u2:p2@dns2.example:853/dns-query?token=2#frag2"},
                {"address": "quic://u3:p3@dns3.example/private#frag3"},
                {"address": "https://dns4.example/dns-query"},
                {"address": "https://dns5.example/dns-query#frag5"},
                {"address": "1.1.1.1"},
                {"address": "[2606:4700:4700::1111]"},
                {"address": "dns.example.com"},
                {"address": "tcp://1.1.1.1:53"},
                {"address": "tls://dns6.example"}
            ]
        }"#;
        let out = redact_json(raw).unwrap();
        for secret in [
            "u:p@", "custom", "token=1", "frag1", "u2:p2@", "token=2", "frag2", "u3:p3@",
            "private", "frag3", "frag5",
        ] {
            assert!(!out.contains(secret), "secret kept: {secret}");
        }
        for normal in [
            "https://dns4.example/dns-query",
            "https://dns5.example/dns-query",
            "1.1.1.1",
            "[2606:4700:4700::1111]",
            "dns.example.com",
            "tcp://1.1.1.1:53",
            "tls://dns6.example",
        ] {
            assert!(out.contains(normal), "normal address lost: {normal}\n{out}");
        }
    }
}
