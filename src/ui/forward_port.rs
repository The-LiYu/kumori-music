//! Syntactic hints for forwarding setup. No network lookups, port probes,
//! or inference of the user's local address or existing forwarding rule.

use std::net::Ipv4Addr;

// Keep this subset in sync with the room transport's explicit numeric IPv4
// policy. Runtime hosting still verifies that the address belongs to this PC.
fn remote_unicast(ip: Ipv4Addr) -> bool {
    (1..224).contains(&ip.octets()[0])
        && !ip.is_loopback()
        && !ip.is_link_local()
        && ip != Ipv4Addr::new(100, 100, 100, 200)
}

fn valid_dns(host: &str) -> bool {
    // Match the remote endpoint grammar, not a general URL parser: don't
    // suggest a target port from a bare label, trailing dot or numeric shorthand.
    let Some((_, tld)) = host.rsplit_once('.') else {
        return false;
    };
    !tld.eq_ignore_ascii_case("localhost")
        && !tld.eq_ignore_ascii_case("local")
        && tld.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// A possible target port only if the pasted public entry has the syntax
/// understood by the transport. A TCP forward may use a different local port.
pub(super) fn external_port(input: &str) -> Option<u16> {
    let (host, port) = input.trim().rsplit_once(':')?;
    if host.len() > 253
        || !(1..=5).contains(&port.len())
        || !port.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|&port| port > 0)?;
    let valid_host = match host.parse::<Ipv4Addr>() {
        Ok(ip) => remote_unicast(ip),
        Err(_) => valid_dns(host),
    };
    valid_host.then_some(port)
}

/// Fill only the missing port of an already entered IPv4. Even a malformed
/// existing port is left alone, so the UI can flag it instead of rewriting it.
pub(super) fn complete_same_port(local: &str, external: &str) -> Option<String> {
    let local = local.trim();
    let ip = local
        .strip_suffix(':')
        .unwrap_or(local)
        .parse::<Ipv4Addr>()
        .ok()?;
    if ip != Ipv4Addr::LOCALHOST && !remote_unicast(ip) {
        return None;
    }
    Some(format!("{ip}:{}", external_port(external)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_port_from_complete_explicit_endpoints() {
        for (endpoint, port) in [
            ("  Frp-Gate.Example.NET:00443\r\n", 443),
            ("205.88.1.2:65535", 65535),
            ("100.64.2.3:49153", 49153),
            ("192.168.4.23:1", 1),
        ] {
            assert_eq!(external_port(endpoint), Some(port), "{endpoint}");
        }
    }

    #[test]
    fn rejects_partial_or_nontransport_endpoints() {
        for text in [
            "51400",
            "name:488",
            "example.net",
            "example.net:",
            "example.net:0",
            "example.net:65536",
            "example.net:000080",
            "example.net:+80",
            "example.net:８０",
            "example.net: 80",
            "example.net:80/path",
            "example.net:80 extra",
            "https://example.net:80",
            "user@example.net:80",
            "example.LOCAL:80",
            "example.LocalHost:80",
            "example.net.:80",
            "-x.example.net:80",
            "x-.example.net:80",
            "日本.example.net:80",
            "example.1com:80",
            "192.168.001.2:80",
            "0.2.3.4:80",
            "127.0.0.1:80",
            "169.254.169.254:80",
            "100.100.100.200:80",
            "224.2.3.4:80",
            "240.2.3.4:80",
            "[::1]:80",
        ] {
            assert_eq!(external_port(text), None, "{text}");
        }
        let long_label = format!("{}.example.net:80", "a".repeat(64));
        assert_eq!(external_port(&long_label), None);
        let long_host = format!("a.{}.org:80", vec!["a".repeat(63); 4].join("."));
        assert_eq!(external_port(&long_host), None);
    }

    #[test]
    fn fills_only_an_entered_ipv4_without_port() {
        let ext = "sakura-gate.example.net:44817";
        assert_eq!(
            complete_same_port("  127.0.0.1: ", ext).as_deref(),
            Some("127.0.0.1:44817")
        );
        assert_eq!(
            complete_same_port("192.168.2.7", ext).as_deref(),
            Some("192.168.2.7:44817")
        );
        assert_eq!(
            complete_same_port("100.111.22.7:", ext).as_deref(),
            Some("100.111.22.7:44817")
        );
        assert_eq!(complete_same_port("127.0.0.1:", "invalid"), None);
    }

    #[test]
    fn never_guesses_an_ip_or_overwrites_even_an_invalid_manual_port() {
        let ext = "sakura-gate.example.net:44817";
        for local in [
            "",
            ":",
            ":4070",
            "localhost",
            "127.1",
            "127.0.0.2",
            "127.00.0.1",
            "127.0.0.1:1", // explicit internal port differs from public port
            "127.0.0.1:44817",
            "127.0.0.1:0",
            "127.0.0.1:65536",
            "127.0.0.1:...",
            "127.0.0.1::",
            "127.0.0.1 :",
            "192.168.2.7:39500",
            "0.0.0.0:",
            "255.255.255.255:",
            "169.254.1.1",
            "100.100.100.200",
            "192.168.2.7/24",
        ] {
            assert_eq!(complete_same_port(local, ext), None, "{local}");
        }
    }
}
