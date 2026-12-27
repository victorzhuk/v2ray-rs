use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Validates a TUN interface name: non-empty, at most 15 chars, restricted to
/// lowercase letters, digits, `_` and `-`. Mirrors the core model's rule so the
/// helper stays dependency-free.
pub fn validate_iface(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 15 {
        return Err(format!("invalid interface name: {name:?}"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(format!("invalid interface name: {name:?}"));
    }
    Ok(())
}

/// Parses a sysfs `tun_flags` attribute (hex with optional `0x` prefix).
/// Requires `IFF_TUN` (`0x0001`) and rejects `IFF_TAP` (`0x0002`).
pub(crate) fn parse_tun_flags(raw: &str) -> bool {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    let Ok(flags) = u32::from_str_radix(hex, 16) else {
        return false;
    };
    (flags & 0x0001 != 0) && (flags & 0x0002 == 0)
}

/// Reports whether `iface` is a TUN (L3) device by checking `tun_flags` in
/// sysfs (`IFF_TUN` set and `IFF_TAP` clear). Non-TUN links (`lo`, NICs,
/// bridges, WireGuard, veth) and TAP devices return false.
pub fn is_tun_device(iface: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(format!("/sys/class/net/{iface}/tun_flags")) else {
        return false;
    };
    parse_tun_flags(&raw)
}

/// Parses a sysfs `ifindex` value: positive decimal, whitespace-trimmed.
pub fn parse_ifindex(raw: &str) -> Result<u32, String> {
    let idx: u32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("invalid ifindex: {raw:?}"))?;
    if idx == 0 {
        return Err(format!("invalid ifindex: {raw:?}"));
    }
    Ok(idx)
}

/// Reads the live kernel ifindex of `iface`. `Ok(None)` when the link is
/// absent, so teardown keeps its existing no-op path. A link whose ifindex
/// cannot be read or parsed is an error, never an assumed match.
pub fn read_ifindex(iface: &str) -> Result<Option<u32>, String> {
    let dir = std::path::Path::new("/sys/class/net").join(iface);
    if !dir.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(dir.join("ifindex"))
        .map_err(|e| format!("cannot read ifindex of {iface}: {e}"))?;
    parse_ifindex(&raw)
        .map(Some)
        .map_err(|e| format!("{iface}: {e}"))
}

/// Device-identity pin: refuses to act on a link that reused the name of the
/// device the caller observed. Both indices are named so the operator can tell
/// which tunnel the helper was about to touch.
pub fn check_ifindex(iface: &str, expected: u32, live: u32) -> Result<(), String> {
    if expected == live {
        Ok(())
    } else {
        Err(format!(
            "refusing to act on {iface}: ifindex mismatch (expected {expected}, found {live})"
        ))
    }
}

/// Parses and validates a CIDR string into its address and prefix length.
pub fn parse_cidr(cidr: &str) -> Result<(IpAddr, u8), String> {
    let (ip_str, prefix_str) = cidr
        .split_once('/')
        .ok_or_else(|| format!("invalid cidr (missing prefix): {cidr:?}"))?;
    let ip: IpAddr = ip_str
        .parse()
        .map_err(|_| format!("invalid cidr address: {cidr:?}"))?;
    let prefix: u8 = prefix_str
        .parse()
        .map_err(|_| format!("invalid cidr prefix: {cidr:?}"))?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    if prefix > max {
        return Err(format!("cidr prefix out of range: {cidr:?}"));
    }
    Ok((ip, prefix))
}

/// Parses a TUN address CIDR, requiring the expected family and refusing any
/// non-unicast address. The helper re-checks this because any local process
/// can invoke it directly.
pub fn parse_tun_address(cidr: &str, flag: &str, v6: bool) -> Result<(IpAddr, u8), String> {
    let (ip, prefix) = parse_cidr(cidr)?;
    if ip.is_ipv4() == v6 {
        return Err(format!(
            "{flag} must be an {} CIDR: {cidr:?}",
            if v6 { "IPv6" } else { "IPv4" }
        ));
    }
    if prefix == 0 {
        return Err(format!("{flag} {cidr:?}: prefix length 0 is refused"));
    }
    let invalid = match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_link_local()
        }
        IpAddr::V6(v6) => {
            v6.is_unspecified()
                || v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unicast_link_local()
                || v6.to_ipv4_mapped().is_some()
        }
    };
    if invalid {
        return Err(format!(
            "{flag} {cidr:?}: unspecified, loopback, broadcast, multicast, link-local, and IPv4-mapped addresses are refused"
        ));
    }
    Ok((ip, prefix))
}

/// Resolves the `v2ray-rs-bypass` account UID. `Ok(None)` when the account
/// does not exist; a root UID is refused because it would bypass every process.
pub fn resolve_bypass_uid() -> Result<Option<u32>, String> {
    let name = std::ffi::CString::new("v2ray-rs-bypass")
        .map_err(|_| "invalid bypass account name".to_string())?;
    // SAFETY: `getpwnam` returns a pointer into libc's static passwd storage or
    // null. We copy `pw_uid` immediately while the pointer is valid.
    let pw = unsafe { libc::getpwnam(name.as_ptr()) };
    if pw.is_null() {
        return Ok(None);
    }
    let uid = unsafe { (*pw).pw_uid };
    if uid == 0 {
        return Err("the v2ray-rs-bypass account must not be root".into());
    }
    Ok(Some(uid))
}

/// Refuses a `--bypass-uid` that does not match the resolved bypass account.
pub fn check_bypass_uid(requested: u32, account: Option<u32>) -> Result<(), String> {
    if account != Some(requested) {
        return Err(format!(
            "--bypass-uid {requested} is not the v2ray-rs-bypass account"
        ));
    }
    Ok(())
}

/// Same cap the app enforces on `exclude_routes` (`MAX_EXCLUDE_ROUTES` in
/// `crates/core/src/models/tun.rs`); the helper re-checks it because any local
/// process can invoke it directly.
pub const MAX_EXCLUSIONS: usize = 256;

/// Parses a route exclusion CIDR, refusing prefix 0 and clearing host bits.
pub fn parse_exclusion(cidr: &str) -> Result<(IpAddr, u8), String> {
    let (ip, prefix) = parse_cidr(cidr)?;
    if prefix == 0 {
        return Err(format!("exclusion prefix length 0 refused: {cidr:?}"));
    }
    let network = match ip {
        IpAddr::V4(v4) => Ipv4Addr::from(u32::from(v4) & (u32::MAX << (32 - prefix))).into(),
        IpAddr::V6(v6) => Ipv6Addr::from(u128::from(v6) & (u128::MAX << (128 - prefix))).into(),
    };
    Ok((network, prefix))
}

pub fn check_exclusion_count(count: usize) -> Result<(), String> {
    if count > MAX_EXCLUSIONS {
        return Err(format!(
            "too many exclusions: {count} (max {MAX_EXCLUSIONS})"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iface_rules() {
        for ok in ["tun0", "wg-tun_1", "a", "0123456789abcde"] {
            assert!(validate_iface(ok).is_ok(), "{ok}");
        }
        for bad in ["", "0123456789abcdef", "Tun0", "tun 0", "tun.0"] {
            assert!(validate_iface(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_non_tun_interfaces() {
        // lo always exists but is not a TUN device; a missing name is also false.
        assert!(!is_tun_device("lo"));
        assert!(!is_tun_device("nonexistent-iface-xyz"));
    }

    #[test]
    fn parse_tun_flags_accepts_tun_and_rejects_tap() {
        assert!(parse_tun_flags("0x1001\n"));
        assert!(parse_tun_flags("0x0001"));
        assert!(!parse_tun_flags("0x1002\n"));
        assert!(!parse_tun_flags("0x1003"));
        assert!(!parse_tun_flags("0x0"));
        assert!(!parse_tun_flags("garbage"));
    }

    #[test]
    fn tun_address_requires_the_requested_family() {
        assert!(parse_tun_address("fd00::1/126", "--addr", false).is_err());
        assert!(parse_tun_address("172.19.0.1/30", "--addr6", true).is_err());
    }

    #[test]
    fn tun_address_refuses_non_unicast_zero_link_local_and_v4_mapped() {
        for (cidr, flag, v6) in [
            ("0.0.0.0/0", "--addr", false),
            ("172.19.0.1/0", "--addr", false),
            ("127.0.0.1/8", "--addr", false),
            ("169.254.1.1/16", "--addr", false),
            ("224.0.0.0/4", "--addr", false),
            ("255.255.255.255/32", "--addr", false),
            ("::/0", "--addr6", true),
            ("fd00::1/0", "--addr6", true),
            ("::1/128", "--addr6", true),
            ("fe80::1/64", "--addr6", true),
            ("::ffff:172.19.0.1/126", "--addr6", true),
            ("ff00::/8", "--addr6", true),
        ] {
            let err = parse_tun_address(cidr, flag, v6).unwrap_err();
            assert!(err.contains(flag), "{cidr}: {err}");
        }
        assert!(parse_tun_address("172.19.0.1/30", "--addr", false).is_ok());
        assert!(parse_tun_address("fd00::1/126", "--addr6", true).is_ok());
    }

    #[test]
    fn cidr_v4() {
        assert_eq!(
            parse_cidr("172.19.0.1/30").unwrap(),
            (IpAddr::V4(Ipv4Addr::new(172, 19, 0, 1)), 30)
        );
    }

    #[test]
    fn cidr_v6() {
        assert_eq!(
            parse_cidr("fd00::1/126").unwrap(),
            (IpAddr::V6("fd00::1".parse::<Ipv6Addr>().unwrap()), 126)
        );
    }

    #[test]
    fn cidr_rejects_bad() {
        for bad in ["1.2.3.4", "1.2.3.4/33", "::1/129", "garbage", "1.2.3.4/x"] {
            assert!(parse_cidr(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn exclusion_accepts_host_route() {
        assert_eq!(
            parse_exclusion("10.15.12.100/32").unwrap(),
            (IpAddr::V4(Ipv4Addr::new(10, 15, 12, 100)), 32)
        );
    }

    #[test]
    fn exclusion_clears_host_bits() {
        assert_eq!(
            parse_exclusion("10.1.2.3/8").unwrap(),
            (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)), 8)
        );
        assert_eq!(
            parse_exclusion("fd00::1/64").unwrap(),
            (IpAddr::V6("fd00::".parse::<Ipv6Addr>().unwrap()), 64)
        );
    }

    #[test]
    fn exclusion_refuses_default_prefix() {
        for bad in ["0.0.0.0/0", "::/0", "10.0.0.1/0"] {
            let err = parse_exclusion(bad).unwrap_err();
            assert!(err.contains(&format!("{bad:?}")), "{err}");
        }
    }

    #[test]
    fn exclusion_refuses_out_of_range_prefix() {
        for bad in ["1.2.3.4/33", "::1/129", "garbage", "1.2.3.4", "1.2.3.4/x"] {
            let err = parse_exclusion(bad).unwrap_err();
            assert!(err.contains(&format!("{bad:?}")), "{err}");
        }
    }

    #[test]
    fn exclusion_count_capped_at_256() {
        assert!(check_exclusion_count(0).is_ok());
        assert!(check_exclusion_count(256).is_ok());
        assert!(check_exclusion_count(257).unwrap_err().contains("257"));
    }

    #[test]
    fn ifindex_accepts_positive_decimal() {
        assert_eq!(parse_ifindex("42"), Ok(42));
        assert_eq!(parse_ifindex("  42\n"), Ok(42));
    }

    #[test]
    fn ifindex_refuses_zero_and_garbage() {
        for bad in ["0", "-1", "abc", "", "4.2"] {
            assert!(parse_ifindex(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn ifindex_pin_accepts_matching_index() {
        assert!(check_ifindex("tun0", 17, 17).is_ok());
    }

    #[test]
    fn ifindex_pin_refuses_mismatch_naming_both() {
        let err = check_ifindex("tun0", 17, 99).unwrap_err();
        assert!(err.contains("17") && err.contains("99"), "{err}");
        assert!(err.contains("tun0"), "{err}");
    }

    #[test]
    fn ifindex_missing_link_is_none() {
        // Nothing lives at this sysfs name in the test namespace.
        assert_eq!(read_ifindex("nonexistent-iface-xyz"), Ok(None));
    }
}
