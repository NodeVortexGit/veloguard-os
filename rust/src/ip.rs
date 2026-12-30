//! Addresses and networks, as the policy needs them: one canonical spelling, a
//! mapped IPv6 address judged as the IPv4 one it is, CIDR membership.

use std::net::IpAddr;

/// The address in its canonical form; ::ffff:1.2.3.4 becomes 1.2.3.4, so the
/// IPv4 ranges apply to it too.
pub fn parse(s: &str) -> Result<IpAddr, String> {
    let a: IpAddr = s.parse().map_err(|_| format!("{} does not appear to be an IPv4 or IPv6 address", crate::pyjson::repr(s)))?;
    Ok(match a {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(a),
        v4 => v4,
    })
}

fn bits(a: &IpAddr) -> (u128, u32) {
    match a {
        IpAddr::V4(v) => (u32::from(*v) as u128, 32),
        IpAddr::V6(v) => (u128::from(*v), 128),
    }
}

/// Is `a` inside `cidr`? Err when the network isn't one.
pub fn in_net(a: &IpAddr, cidr: &str) -> Result<bool, String> {
    let bad = || format!("{} isn't a network (a.b.c.d/n)", crate::pyjson::repr(cidr));
    let (net, len) = cidr.trim().split_once('/').map(|(n, l)| (n, Some(l))).unwrap_or((cidr.trim(), None));
    let net: IpAddr = net.parse().map_err(|_| bad())?;
    let (nb, width) = bits(&net);
    let len: u32 = match len { None => width, Some(l) => l.parse().ok().filter(|l| *l <= width).ok_or_else(bad)? };
    let (ab, aw) = bits(a);
    if aw != width {
        return Ok(false);
    }
    let shift = width - len;
    Ok(shift >= 128 || (ab >> shift) == (nb >> shift))
}

/// Python's is_private for the addresses a LAN neighbour can have.
pub fn lan(a: &IpAddr) -> bool {
    match a {
        IpAddr::V4(v) => (v.is_private() || in_net(a, "192.0.0.0/24").unwrap_or(false) || in_net(a, "198.18.0.0/15").unwrap_or(false)
                          || v.is_documentation() || in_net(a, "240.0.0.0/4").unwrap_or(false))
            && !v.is_loopback() && !v.is_link_local() && !v.is_multicast() && !v.is_unspecified() && !v.is_broadcast(),
        IpAddr::V6(_) => in_net(a, "fc00::/7").unwrap_or(false) || in_net(a, "2001:db8::/32").unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_and_mapped() {
        assert_eq!(parse("203.0.113.10").unwrap().to_string(), "203.0.113.10");
        assert_eq!(parse("2001:DB8:0:0:0:0:0:1").unwrap().to_string(), "2001:db8::1");
        assert_eq!(parse("::ffff:127.0.0.1").unwrap().to_string(), "127.0.0.1");
        assert_eq!(parse("::ffff:7f00:1").unwrap().to_string(), "127.0.0.1");
        for bad in ["", "999.1.1.1", "1.2.3", "010.0.0.1", "1.2.3.4 ", "1.2.3.4/8", "fe80::1%eth0", "x"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn membership() {
        let a = |s: &str| parse(s).unwrap();
        assert!(in_net(&a("127.9.9.9"), "127.0.0.0/8").unwrap());
        assert!(!in_net(&a("128.0.0.1"), "127.0.0.0/8").unwrap());
        assert!(in_net(&a("::1"), "::1/128").unwrap() && !in_net(&a("::2"), "::1/128").unwrap());
        assert!(in_net(&a("fe80::1"), "fe80::/10").unwrap() && in_net(&a("1.2.3.4"), "0.0.0.0/0").unwrap());
        assert!(!in_net(&a("1.2.3.4"), "::/0").unwrap());
        assert!(in_net(&a("1.2.3.4"), "nope/8").is_err() && in_net(&a("1.2.3.4"), "1.2.3.4/33").is_err());
    }
}
