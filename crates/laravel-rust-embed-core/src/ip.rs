//! IP address classification and canonicalization for SSRF defense.
//!
//! Classifies IPv4 and IPv6 addresses (including IPv4-mapped, NAT64, 6to4, deprecated
//! IPv4-compatible, and alternative `inet_aton` decimal/octal/hex/shortened IPv4 spellings)
//! as public or non-public, and rejects zoned IPv6 literals (`%`).
//!
//! PHP equivalent: `Embed\Http\IpClassifier`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Non-public IPv4 CIDR ranges blocked by default.
const IPV4_NON_PUBLIC: &[([u8; 4], u8)] = &[
    ([0, 0, 0, 0], 8),          // RFC 1122 "this network"
    ([10, 0, 0, 0], 8),         // RFC 1918 private
    ([100, 64, 0, 0], 10),      // RFC 6598 CGNAT
    ([127, 0, 0, 0], 8),        // RFC 1122 loopback
    ([169, 254, 0, 0], 16),     // RFC 3927 link-local / cloud metadata
    ([172, 16, 0, 0], 12),      // RFC 1918 private
    ([192, 0, 0, 0], 24),       // RFC 6890 IETF protocol assignments
    ([192, 0, 2, 0], 24),       // RFC 5737 TEST-NET-1
    ([192, 88, 99, 0], 24),     // RFC 3068 6to4 relay anycast
    ([192, 168, 0, 0], 16),     // RFC 1918 private
    ([198, 18, 0, 0], 15),      // RFC 2544 benchmarking
    ([198, 51, 100, 0], 24),    // RFC 5737 TEST-NET-2
    ([203, 0, 113, 0], 24),     // RFC 5737 TEST-NET-3
    ([224, 0, 0, 0], 4),        // RFC 5771 multicast
    ([240, 0, 0, 0], 4),        // RFC 1112 reserved
    ([255, 255, 255, 255], 32), // Limited broadcast
];

/// Non-public IPv6 CIDR ranges blocked by default.
const IPV6_NON_PUBLIC: &[([u8; 16], u8)] = &[
    ([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 128), // ::
    ([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], 128), // ::1
    ([0xfc, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 7), // fc00::/7 ULA
    ([0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 10), // fe80::/10 link-local
    ([0xfe, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 10), // fec0::/10 site-local
    ([0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8), // ff00::/8 multicast
    ([0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 32), // 2001:db8::/32 documentation
    ([0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 64), // 100::/64 discard
    ([0x20, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 32), // 2001::/32 Teredo
    ([0, 0x64, 0xff, 0x9b, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 48), // 64:ff9b:1::/48 NAT64 local
];

/// Classifies IP addresses and normalizes alternative IP literal spellings.
///
/// PHP equivalent: `Embed\Http\IpClassifier`.
#[derive(Debug, Clone, Copy)]
pub struct IpClassifier;

impl IpClassifier {
    /// Returns `true` if `ip` parses as a globally routable public IP address.
    ///
    /// Rejects non-IP strings, zoned IPv6 literals (containing `%`), private/loopback/link-local
    /// ranges, embedded non-public IPv4 addresses inside IPv6, and alternative `inet_aton` spellings
    /// of non-public IPv4 addresses.
    ///
    /// PHP equivalent: `IpClassifier::isPublic($ip)`.
    #[must_use]
    pub fn is_public(ip: &str) -> bool {
        let Some(addr) = Self::parse_ip(ip) else {
            return false;
        };
        Self::is_public_addr(addr)
    }

    /// Returns `true` if `addr` is a globally routable public IP address.
    #[must_use]
    pub fn is_public_addr(addr: IpAddr) -> bool {
        match addr {
            IpAddr::V4(v4) => !in_v4_networks(v4.octets()),
            IpAddr::V6(v6) => {
                let octets = v6.octets();
                if let Some(embedded) = embedded_ipv4(octets) {
                    return !in_v4_networks(embedded);
                }
                !in_v6_networks(octets)
            }
        }
    }

    /// Returns the canonical textual form of an IP literal, including `inet_aton` spellings
    /// (decimal, octal, hex, and shortened IPv4), or `None` when `value` is a hostname or zoned
    /// IPv6 literal.
    ///
    /// PHP equivalent: `IpClassifier::canonical($value)`.
    #[must_use]
    pub fn canonical(value: &str) -> Option<String> {
        let addr = Self::parse_ip(value)?;
        Some(format_canonical(addr))
    }

    /// Parses an IP literal (IPv4, IPv6, bracketed IPv6, or `inet_aton` spelling) into an `IpAddr`.
    /// Rejects zoned IPv6 literals containing `%`.
    #[must_use]
    pub fn parse_ip(value: &str) -> Option<IpAddr> {
        let unwrapped = unwrap_brackets(value);
        if unwrapped.is_empty() || unwrapped.contains('%') {
            return None;
        }
        if let Ok(addr) = unwrapped.parse::<IpAddr>() {
            return Some(addr);
        }
        parse_inet_aton(unwrapped).map(IpAddr::V4)
    }

    /// Returns `true` when `left` and `right` represent the same address.
    /// IPv4 and its IPv4-mapped IPv6 form (`::ffff:a.b.c.d`) compare equal.
    ///
    /// PHP equivalent: `IpClassifier::equals($left, $right)`.
    #[must_use]
    pub fn equals(left: &str, right: &str) -> bool {
        let (Some(a), Some(b)) = (Self::parse_ip(left), Self::parse_ip(right)) else {
            return false;
        };
        if a == b {
            return true;
        }
        match (as_ipv4_or_mapped(a), as_ipv4_or_mapped(b)) {
            (Some(a4), Some(b4)) => a4 == b4,
            _ => false,
        }
    }
}

fn format_canonical(addr: IpAddr) -> String {
    match addr {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            // Match inet_ntop formatting: IPv4-mapped ::ffff:a.b.c.d prints dotted quad.
            let octets = v6.octets();
            if octets[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff] {
                return format!(
                    "::ffff:{}.{}.{}.{}",
                    octets[12], octets[13], octets[14], octets[15]
                );
            }
            // Deprecated IPv4-compatible ::a.b.c.d (excluding :: and ::1).
            if octets[..12] == [0; 12]
                && !(octets[12] == 0 && octets[13] == 0 && octets[14] == 0 && octets[15] <= 1)
            {
                return format!("::{}.{}.{}.{}", octets[12], octets[13], octets[14], octets[15]);
            }
            Ipv6Addr::from(octets).to_string()
        }
    }
}

fn unwrap_brackets(value: &str) -> &str {
    if value.len() >= 2 && value.starts_with('[') && value.ends_with(']') {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn as_ipv4_or_mapped(addr: IpAddr) -> Option<[u8; 4]> {
    match addr {
        IpAddr::V4(v4) => Some(v4.octets()),
        IpAddr::V6(v6) => {
            let o = v6.octets();
            if o[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff] {
                Some([o[12], o[13], o[14], o[15]])
            } else {
                None
            }
        }
    }
}

fn embedded_ipv4(o: [u8; 16]) -> Option<[u8; 4]> {
    // IPv4-mapped ::ffff:0:0/96
    if o[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff] {
        return Some([o[12], o[13], o[14], o[15]]);
    }
    // IPv4-translated ::ffff:0:0:0/96
    if o[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0] {
        return Some([o[12], o[13], o[14], o[15]]);
    }
    // NAT64 well-known prefix 64:ff9b::/96
    if o[..12] == [0, 0x64, 0xff, 0x9b, 0, 0, 0, 0, 0, 0, 0, 0] {
        return Some([o[12], o[13], o[14], o[15]]);
    }
    // 6to4 2002::/16 (bits 16..47)
    if o[0] == 0x20 && o[1] == 0x02 {
        return Some([o[2], o[3], o[4], o[5]]);
    }
    // Deprecated IPv4-compatible ::/96 (note: :: and ::1 are also in IPV4 0.0.0.0/8)
    if o[..12] == [0; 12] {
        return Some([o[12], o[13], o[14], o[15]]);
    }
    None
}

fn in_v4_networks(octets: [u8; 4]) -> bool {
    IPV4_NON_PUBLIC
        .iter()
        .any(|(net, bits)| in_cidr(&octets, net, *bits))
}

fn in_v6_networks(octets: [u8; 16]) -> bool {
    IPV6_NON_PUBLIC
        .iter()
        .any(|(net, bits)| in_cidr(&octets, net, *bits))
}

fn in_cidr(addr: &[u8], network: &[u8], bits: u8) -> bool {
    if addr.len() != network.len() {
        return false;
    }
    let full = usize::from(bits / 8);
    if addr[..full] != network[..full] {
        return false;
    }
    let rem = bits % 8;
    if rem == 0 {
        return true;
    }
    let mask = !((1u8 << (8 - rem)) - 1);
    (addr[full] & mask) == (network[full] & mask)
}

/// Parses glibc `inet_aton`-style IPv4 spellings: decimal (`2130706433`), shortened (`127.1`),
/// octal (`0177.0.0.1`), and hex (`0x7f000001`, `0x7f.0.0.1`).
fn parse_inet_aton(host: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }

    let mut nums = Vec::with_capacity(parts.len());
    for part in &parts {
        nums.push(parse_aton_component(part)?);
    }

    match nums.len() {
        1 => {
            let v = u32::try_from(nums[0]).ok()?;
            Some(Ipv4Addr::from(v))
        }
        2 => {
            if nums[0] > 0xff || nums[1] > 0x00ff_ffff {
                return None;
            }
            let a = nums[0] as u8;
            let rest = (nums[1] as u32).to_be_bytes();
            Some(Ipv4Addr::new(a, rest[1], rest[2], rest[3]))
        }
        3 => {
            if nums[0] > 0xff || nums[1] > 0xff || nums[2] > 0xffff {
                return None;
            }
            let a = nums[0] as u8;
            let b = nums[1] as u8;
            let rest = (nums[2] as u16).to_be_bytes();
            Some(Ipv4Addr::new(a, b, rest[0], rest[1]))
        }
        4 => {
            if nums.iter().any(|&n| n > 0xff) {
                return None;
            }
            Some(Ipv4Addr::new(
                nums[0] as u8,
                nums[1] as u8,
                nums[2] as u8,
                nums[3] as u8,
            ))
        }
        _ => None,
    }
}

fn parse_aton_component(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        if hex.is_empty() || hex.len() > 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return u64::from_str_radix(hex, 16).ok();
    }
    if part.len() > 1 && part.starts_with('0') {
        if part.len() > 11 || !part.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return None;
        }
        return u64::from_str_radix(part, 8).ok();
    }
    if part.len() > 10 || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zoned_ipv6() {
        assert!(!IpClassifier::is_public("fe80::1%eth0"));
        assert!(!IpClassifier::is_public("[fe80::1%eth0]"));
        assert_eq!(IpClassifier::canonical("fe80::1%eth0"), None);
    }

    #[test]
    fn classifies_embedded_and_aton_addresses() {
        assert!(!IpClassifier::is_public("2130706433"));
        assert!(!IpClassifier::is_public("0177.0.0.1"));
        assert!(!IpClassifier::is_public("0x7f000001"));
        assert!(!IpClassifier::is_public("::ffff:127.0.0.1"));
        assert!(!IpClassifier::is_public("64:ff9b::7f00:1"));
        assert!(!IpClassifier::is_public("2002:c0a8:1::"));
        assert!(IpClassifier::is_public("8.8.8.8"));
        assert!(IpClassifier::is_public("134744072"));
        assert!(IpClassifier::is_public("::ffff:8.8.8.8"));
    }
}
