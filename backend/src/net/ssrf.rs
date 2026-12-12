//! SSRF guard: decides which destination addresses outbound requests may reach.
//!
//! The guard runs in two places, both wired up by [`crate::net::client`]:
//! - in the DNS resolver, on the exact addresses the connection will use, so
//!   DNS rebinding cannot slip a private address in after an earlier check;
//! - on every URL (initial request and each redirect), because IP-literal
//!   hosts never go through the resolver.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use ipnet::IpNet;
use url::{Host, Url};

/// Cloud metadata endpoints. Always blocked, even with `allow_private` or an
/// allowlist entry that covers them.
const METADATA: &[&str] = &[
    "169.254.169.254/32", // AWS, GCP, Azure, OpenStack, DigitalOcean
    "169.254.170.2/32",   // AWS ECS task metadata
    "100.100.100.200/32", // Alibaba Cloud
    "fd00:ec2::254/128",  // AWS IPv6
];

/// Ranges that are not public unicast internet addresses.
const BLOCKED_V4: &[&str] = &[
    "0.0.0.0/8",       // "this network"
    "10.0.0.0/8",      // private
    "100.64.0.0/10",   // carrier-grade NAT
    "127.0.0.0/8",     // loopback
    "169.254.0.0/16",  // link-local
    "172.16.0.0/12",   // private
    "192.0.0.0/24",    // IETF protocol assignments
    "192.0.2.0/24",    // documentation
    "192.88.99.0/24",  // 6to4 relay anycast
    "192.168.0.0/16",  // private
    "198.18.0.0/15",   // benchmarking
    "198.51.100.0/24", // documentation
    "203.0.113.0/24",  // documentation
    "224.0.0.0/4",     // multicast
    "240.0.0.0/4",     // reserved, includes broadcast
];

const BLOCKED_V6: &[&str] = &[
    "::/128",        // unspecified
    "::1/128",       // loopback
    "100::/64",      // discard
    "2001:db8::/32", // documentation
    "fc00::/7",      // unique local
    "fe80::/10",     // link-local
    "fec0::/10",     // deprecated site-local
    "ff00::/8",      // multicast
];

/// Why a destination was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    Scheme(String),
    Metadata(IpAddr),
    Private(IpAddr),
    NoAddresses(String),
}

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Blocked::Scheme(s) => write!(f, "blocked: scheme {s:?} is not http or https"),
            Blocked::Metadata(ip) => write!(f, "blocked: cloud metadata address ({ip})"),
            Blocked::Private(ip) => write!(f, "blocked: private address ({ip})"),
            Blocked::NoAddresses(h) => write!(f, "blocked: {h} resolved to no addresses"),
        }
    }
}

impl std::error::Error for Blocked {}

/// An admin allowlist entry from `LOOKOUT_SSRF_ALLOW`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowEntry {
    /// Any address in this network may be reached.
    Net(IpNet),
    /// This exact host name may resolve to non-public addresses.
    Host(String),
}

impl FromStr for AllowEntry {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.contains('/') {
            return s
                .parse::<IpNet>()
                .map(|n| AllowEntry::Net(n.trunc()))
                .map_err(|e| format!("{s:?} is not a valid CIDR: {e}"));
        }
        if let Ok(ip) = s.parse::<IpAddr>() {
            return Ok(AllowEntry::Net(IpNet::from(ip)));
        }
        let host = s.trim_end_matches('.').to_ascii_lowercase();
        let valid = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
        if valid {
            Ok(AllowEntry::Host(host))
        } else {
            Err(format!("{s:?} is not a CIDR, IP address or host name"))
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SsrfPolicy {
    pub allow: Vec<AllowEntry>,
    /// Allow every non-public range except cloud metadata.
    pub allow_private: bool,
}

impl SsrfPolicy {
    /// Policy for talking to the local process itself (health checks).
    pub fn local() -> Self {
        Self {
            allow: Vec::new(),
            allow_private: true,
        }
    }

    /// Check a URL before a request or redirect is followed. Only IP-literal
    /// hosts can be judged here; names are checked after resolution.
    pub fn check_url(&self, url: &Url) -> Result<(), Blocked> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Blocked::Scheme(url.scheme().to_owned()));
        }
        match url.host() {
            Some(Host::Ipv4(ip)) => self.check_ip(None, IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => self.check_ip(None, IpAddr::V6(ip)),
            Some(Host::Domain(_)) | None => Ok(()),
        }
    }

    /// Check one resolved address for `host` (`None` for IP literals).
    pub fn check_ip(&self, host: Option<&str>, ip: IpAddr) -> Result<(), Blocked> {
        let ip = canonical(ip);
        if in_any(METADATA, ip) {
            return Err(Blocked::Metadata(ip));
        }
        if !is_non_public(ip) || self.allow_private || self.allows(host, ip) {
            return Ok(());
        }
        Err(Blocked::Private(ip))
    }

    /// Whether `host` is listed by name in `LOOKOUT_SSRF_ALLOW`.
    pub fn allows_host(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.allow
            .iter()
            .any(|entry| matches!(entry, AllowEntry::Host(h) if *h == host))
    }

    fn allows(&self, host: Option<&str>, ip: IpAddr) -> bool {
        let host = host.map(|h| h.trim_end_matches('.').to_ascii_lowercase());
        self.allow.iter().any(|entry| match entry {
            AllowEntry::Net(net) => net.contains(&ip),
            AllowEntry::Host(h) => host.as_deref() == Some(h.as_str()),
        })
    }
}

/// Unwrap IPv4 addresses carried inside IPv6 (mapped, compatible, NAT64) so
/// they are judged by the IPv4 rules.
fn canonical(ip: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = ip else { return ip };
    if let Some(v4) = v6.to_ipv4_mapped() {
        return IpAddr::V4(v4);
    }
    let seg = v6.segments();
    let embedded = || {
        Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        )
    };
    // IPv4-compatible ::a.b.c.d (deprecated, but still parsed by stacks).
    if seg[..6] == [0; 6] && v6 != Ipv6Addr::UNSPECIFIED && v6 != Ipv6Addr::LOCALHOST {
        return IpAddr::V4(embedded());
    }
    // NAT64 well-known prefix 64:ff9b::/96.
    if seg[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return IpAddr::V4(embedded());
    }
    ip
}

fn is_non_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(_) => in_any(BLOCKED_V4, ip),
        IpAddr::V6(v6) => {
            // 6to4 (2002::/16) embeds an IPv4 address in bits 16..48.
            let seg = v6.segments();
            if seg[0] == 0x2002 {
                let v4 = Ipv4Addr::new(
                    (seg[1] >> 8) as u8,
                    seg[1] as u8,
                    (seg[2] >> 8) as u8,
                    seg[2] as u8,
                );
                return is_non_public(IpAddr::V4(v4));
            }
            in_any(BLOCKED_V6, ip)
        }
    }
}

fn in_any(ranges: &[&str], ip: IpAddr) -> bool {
    ranges
        .iter()
        .map(|r| r.parse::<IpNet>().expect("static range is valid"))
        .any(|net| net.contains(&ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn classification_table() {
        let policy = SsrfPolicy::default();
        let cases: &[(&str, bool)] = &[
            // public
            ("93.184.215.14", true),
            ("1.1.1.1", true),
            ("2606:4700:4700::1111", true),
            ("::ffff:93.184.215.14", true),
            // IPv4 blocked ranges
            ("0.0.0.0", false),
            ("10.1.2.3", false),
            ("100.64.0.1", false),
            ("127.0.0.1", false),
            ("127.255.255.254", false),
            ("169.254.1.1", false),
            ("172.16.0.1", false),
            ("172.31.255.255", false),
            ("192.0.2.1", false),
            ("192.168.1.1", false),
            ("198.18.0.1", false),
            ("224.0.0.1", false),
            ("239.255.255.250", false),
            ("255.255.255.255", false),
            // edges just outside private ranges
            ("172.32.0.1", true),
            ("11.0.0.1", true),
            // IPv6 blocked ranges
            ("::", false),
            ("::1", false),
            ("fc00::1", false),
            ("fd12:3456::1", false),
            ("fe80::1", false),
            ("ff02::1", false),
            ("2001:db8::1", false),
            // IPv4 inside IPv6
            ("::ffff:127.0.0.1", false),
            ("::ffff:10.0.0.1", false),
            ("::127.0.0.1", false),
            ("64:ff9b::a00:1", false),
            ("2002:c0a8:0101::1", false),
            // metadata
            ("169.254.169.254", false),
            ("::ffff:169.254.169.254", false),
            ("fd00:ec2::254", false),
            ("100.100.100.200", false),
        ];
        for (addr, allowed) in cases {
            assert_eq!(
                policy.check_ip(None, ip(addr)).is_ok(),
                *allowed,
                "{addr} expected allowed={allowed}"
            );
        }
    }

    #[test]
    fn odd_ipv4_encodings_in_urls_are_normalised_and_blocked() {
        let policy = SsrfPolicy::default();
        for raw in [
            "http://127.1/",
            "http://0177.0.0.1/",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0x7f.0.0.1/",
            "http://[::ffff:7f00:1]/",
            "http://169.254.169.254/latest/meta-data/",
        ] {
            let url = Url::parse(raw).unwrap();
            assert!(policy.check_url(&url).is_err(), "{raw} should be blocked");
        }
        // Zone ids do not parse at all, so they can never be fetched.
        assert!(Url::parse("http://[fe80::1%25eth0]/").is_err());
        assert!(
            policy
                .check_url(&Url::parse("https://example.com/").unwrap())
                .is_ok()
        );
    }

    #[test]
    fn non_http_schemes_are_blocked() {
        let policy = SsrfPolicy::default();
        for raw in ["file:///etc/passwd", "ftp://example.com/", "gopher://x/"] {
            let err = policy.check_url(&Url::parse(raw).unwrap()).unwrap_err();
            assert!(matches!(err, Blocked::Scheme(_)), "{raw}");
        }
    }

    #[test]
    fn allow_private_still_blocks_metadata() {
        let policy = SsrfPolicy {
            allow: vec!["169.254.0.0/16".parse().unwrap()],
            allow_private: true,
        };
        assert!(policy.check_ip(None, ip("10.0.0.1")).is_ok());
        assert!(policy.check_ip(None, ip("169.254.1.1")).is_ok());
        assert_eq!(
            policy.check_ip(None, ip("169.254.169.254")),
            Err(Blocked::Metadata(ip("169.254.169.254")))
        );
    }

    #[test]
    fn allowlist_by_cidr_and_host() {
        let policy = SsrfPolicy {
            allow: vec![
                "10.20.0.0/16".parse().unwrap(),
                "192.168.1.5".parse().unwrap(),
                "Intranet.Example.".parse().unwrap(),
            ],
            allow_private: false,
        };
        assert!(policy.check_ip(None, ip("10.20.3.4")).is_ok());
        assert!(policy.check_ip(None, ip("10.21.0.1")).is_err());
        assert!(policy.check_ip(None, ip("192.168.1.5")).is_ok());
        assert!(policy.check_ip(None, ip("192.168.1.6")).is_err());
        assert!(
            policy
                .check_ip(Some("intranet.example"), ip("10.99.0.1"))
                .is_ok()
        );
        assert!(
            policy
                .check_ip(Some("other.example"), ip("10.99.0.1"))
                .is_err()
        );
    }

    #[test]
    fn allow_entry_parsing() {
        assert_eq!(
            "10.0.0.0/8".parse::<AllowEntry>().unwrap(),
            AllowEntry::Net("10.0.0.0/8".parse().unwrap())
        );
        assert_eq!(
            "10.1.2.3/8".parse::<AllowEntry>().unwrap(),
            AllowEntry::Net("10.0.0.0/8".parse().unwrap())
        );
        assert!("10.0.0.0/40".parse::<AllowEntry>().is_err());
        assert!("bad host!".parse::<AllowEntry>().is_err());
    }
}
