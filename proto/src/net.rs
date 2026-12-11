//! Network address classification shared across crates to enforce consistent SSRF blocking.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Returns `true` if `ip` falls in any IANA non-global / special-purpose range
/// (RFC 6890, RFC 6598, RFC 6052, RFC 4193) and must not be reached by untrusted
/// outbound fetches or wildcard egress rules.
pub fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_non_public_v4(v4),
        IpAddr::V6(v6) => is_non_public_v6(v6),
    }
}

fn is_non_public_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 0 // 0.0.0.0/8 ("This host on this network", RFC 1122 / RFC 6890)
        || o[0] == 10 // 10.0.0.0/8 (Private-Use, RFC 1918)
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 (Shared Address Space / CGNAT, RFC 6598)
        || o[0] == 127 // 127.0.0.0/8 (Loopback, RFC 1122)
        || (o[0] == 169 && o[1] == 254) // 169.254.0.0/16 (Link-Local / cloud metadata, RFC 3927)
        || (o[0] == 172 && (o[1] & 0xf0) == 16) // 172.16.0.0/12 (Private-Use, RFC 1918)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24 (IETF Protocol Assignments, RFC 6890)
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // 192.0.2.0/24 (TEST-NET-1, RFC 5737)
        || (o[0] == 192 && o[1] == 88 && o[2] == 99) // 192.88.99.0/24 (deprecated 6to4 relay anycast, RFC 7526)
        || (o[0] == 192 && o[1] == 168) // 192.168.0.0/16 (Private-Use, RFC 1918)
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15 (Benchmarking, RFC 2544)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // 198.51.100.0/24 (TEST-NET-2, RFC 5737)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // 203.0.113.0/24 (TEST-NET-3, RFC 5737)
        || o[0] >= 224 // 224.0.0.0/4 (Multicast) and 240.0.0.0/4 (Reserved / Broadcast 255.255.255.255)
}

fn is_non_public_v6(v6: Ipv6Addr) -> bool {
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_non_public_v4(v4);
    }
    let s = v6.segments();
    // RFC 6052 well-known NAT64 prefix 64:ff9b::/96 embeds an IPv4 address in the low 32 bits.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return is_non_public_v4(Ipv4Addr::new(a, b, c, d));
    }
    v6.is_unspecified() // ::/128
        || v6.is_loopback() // ::1/128
        || v6.is_multicast() // ff00::/8
        || s[0..6] == [0, 0, 0, 0, 0, 0] // ::/96 (deprecated IPv4-compatible, RFC 4291)
        || s[0..6] == [0, 0, 0, 0, 0xffff, 0] // ::ffff:0:0:0/96 (IPv4-translated, RFC 2765)
        || (s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 0x0001) // 64:ff9b:1::/48 (Local-Use NAT64, RFC 8215)
        || s[0..4] == [0x0100, 0, 0, 0] // 100::/64 (Discard-Only, RFC 6666 / RFC 6890)
        || (s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0x0000) // 2001:2::/48 (Benchmarking, RFC 5180 / RFC 6890)
        || (s[0] & 0xfe00) == 0xfc00 // fc00::/7 (Unique Local Address, RFC 4193)
        || (s[0] & 0xffc0) == 0xfe80 // fe80::/10 (Link-Local Unicast, RFC 4291)
        || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 (deprecated Site-Local, RFC 3879)
        || (s[0] == 0x2001 && s[1] == 0x0db8) // 2001:db8::/32 (Documentation, RFC 3849)
        // Tunnels whose far end is an IPv4 address that may be private:
        || (s[0] == 0x2001 && s[1] == 0x0000) // 2001::/32 (Teredo, RFC 4380)
        || s[0] == 0x2002 // 2002::/16 (6to4, RFC 3056)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn non_public(s: &str) -> bool {
        is_non_public_ip(s.parse().unwrap())
    }

    #[test]
    fn ipv4_special_purpose_ranges_are_non_public() {
        for blocked in [
            "0.0.0.0",
            "0.1.2.3",
            "0.255.255.255",
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.0.1",
            "192.168.255.254",
            "198.18.0.1",
            "198.19.255.254",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert!(non_public(blocked), "expected {blocked} to be non-public");
        }
    }

    #[test]
    fn ipv4_public_and_range_adjacent_addresses_are_public() {
        for allowed in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "100.63.255.255",
            "100.128.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "192.0.1.1",
            "198.17.255.255",
            "198.20.0.1",
            "223.255.255.255",
        ] {
            assert!(!non_public(allowed), "expected {allowed} to be public");
        }
    }

    #[test]
    fn ipv6_special_mapped_and_nat64_ranges_are_classified_correctly() {
        for blocked in [
            "::",
            "::1",
            "::127.0.0.1",
            "::169.254.169.254",
            "::10.0.0.1",
            "::ffff:0:127.0.0.1",
            "64:ff9b:1::1",
            "100::1",
            "2001:2::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:0.1.2.3",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:100.64.0.1",
            "::ffff:169.254.169.254",
            "::ffff:192.168.1.1",
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b::a00:1",
            "64:ff9b::6440:1",
            "64:ff9b::0:1",
        ] {
            assert!(non_public(blocked), "expected {blocked} to be non-public");
        }

        for allowed in [
            "2606:2800:220:1::",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "2001:db9::1",
            "::ffff:1.1.1.1",
            "::ffff:93.184.216.34",
            "64:ff9b::101:101",
            "64:ff9b::808:808",
        ] {
            assert!(!non_public(allowed), "expected {allowed} to be public");
        }
    }

    #[test]
    fn tunnels_relays_and_cloud_metadata_addresses_are_non_public() {
        for blocked in [
            "192.88.99.1",
            "169.254.170.2",
            "100.100.100.200",
            "fec0::1",
            "feff::1",
            "2001::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2002::1",
            "2002:7f00:1::1",
            "2002:ffff:ffff::1",
        ] {
            assert!(non_public(blocked), "expected {blocked} to be non-public");
        }
        for allowed in ["192.88.98.1", "192.88.100.1", "2001:200::1", "2003::1"] {
            assert!(!non_public(allowed), "expected {allowed} to be public");
        }
    }
}
