use std::collections::HashSet;
use std::net::IpAddr;

const MAX_DOMAINS: usize = 128;
const MAX_HOSTNAME_BYTES: usize = 253;
const MAX_LABEL_BYTES: usize = 63;

/// Normalize the inline filter while preserving entry order.
pub fn normalize_inline_domains(domains: &[String]) -> Result<Vec<String>, String> {
    normalize_domains(domains, MAX_DOMAINS, "inline")
}

/// Normalize a hostname list up to `max_entries` while preserving entry order.
pub fn normalize_domains(
    domains: &[String],
    max_entries: usize,
    scope: &str,
) -> Result<Vec<String>, String> {
    if domains.len() > max_entries {
        return Err(format!("Use at most {max_entries} {scope} domains"));
    }

    let mut normalized = Vec::with_capacity(domains.len());
    let mut seen = HashSet::with_capacity(domains.len());
    for (index, domain) in domains.iter().enumerate() {
        let domain = domain.trim();
        let domain = domain.strip_suffix('.').unwrap_or(domain);
        if domain.len() > MAX_HOSTNAME_BYTES
            || domain.parse::<IpAddr>().is_ok()
            || !domain.split('.').all(valid_label)
        {
            return Err(format!(
                "Inline domain {} must be a bare ASCII hostname",
                index + 1
            ));
        }
        let domain = domain.to_ascii_lowercase();
        if !seen.insert(domain.clone()) {
            return Err(format!("Inline domain {} is a duplicate", index + 1));
        }
        normalized.push(domain);
    }
    Ok(normalized)
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= MAX_LABEL_BYTES
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_case_whitespace_and_one_final_dot() {
        let domains = [" Example.COM. ".into(), "XN--BCHER-KVA.Example".into()];
        assert_eq!(
            normalize_inline_domains(&domains).unwrap(),
            ["example.com", "xn--bcher-kva.example"]
        );
    }

    #[test]
    fn rejects_invalid_and_duplicate_domains() {
        for invalid in [
            "",
            "  ",
            ".",
            ".example.com",
            "example.com..",
            "example..com",
            "*.example.com",
            "https://example.com",
            "example.com:443",
            "example.com,example.org",
            "example_com",
            "-example.com",
            "example-.com",
            "bücher.example",
            "127.0.0.1.",
            "::1",
        ] {
            assert!(
                normalize_inline_domains(&[invalid.into()]).is_err(),
                "{invalid:?}"
            );
        }
        let domains = ["example.com".into(), " Example.COM. ".into()];
        assert_eq!(
            normalize_inline_domains(&domains).unwrap_err(),
            "Inline domain 2 is a duplicate"
        );
    }

    #[test]
    fn inline_domains_refuse_129_entries() {
        let domains: Vec<String> = (0..129).map(|i| format!("h{i}.example")).collect();
        assert_eq!(
            normalize_inline_domains(&domains).unwrap_err(),
            "Use at most 128 inline domains"
        );
    }

    #[test]
    fn enforces_hostname_label_and_list_bounds() {
        let label = "a".repeat(63);
        let longest = format!("{label}.{label}.{label}.{}", "b".repeat(61));
        assert!(normalize_inline_domains(&[format!("{longest}.")]).is_ok());
        assert!(normalize_inline_domains(&[format!("{longest}b")]).is_err());
        assert!(normalize_inline_domains(&[format!("{label}a.example")]).is_err());

        let mut domains: Vec<_> = (0..128).map(|i| format!("h{i}.example")).collect();
        assert!(normalize_inline_domains(&domains).is_ok());
        domains.push("extra.example".into());
        assert!(normalize_inline_domains(&domains).is_err());
    }
}
