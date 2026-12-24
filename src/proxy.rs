//! The visitor's address behind reverse proxies. `X-Forwarded-For` is only believed when it comes
//! from a trusted proxy, and only as far as trusted proxies wrote it: visitors can send it too.

use std::net::{IpAddr, SocketAddr};

use axum::http::HeaderMap;

/// `private` (loopback and private networks), single addresses and networks (`203.0.113.0/24`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedProxies {
    private: bool,
    nets: Vec<(IpAddr, u8)>,
}

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(v) => (u128::from(u32::from(v)) << 96, 32),
        IpAddr::V6(v) => (v.into(), 128),
    }
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    }
}

impl TrustedProxies {
    /// `none` trusts nobody. `Err` carries the entry that is wrong.
    pub fn parse(list: &[String]) -> Result<TrustedProxies, String> {
        let mut t = TrustedProxies { private: false, nets: Vec::new() };
        for e in list {
            match e.to_ascii_lowercase().as_str() {
                "private" => t.private = true,
                "none" => {}
                s => {
                    let (ip, len) = s.split_once('/').map_or((s, None), |(ip, len)| (ip, Some(len)));
                    let ip: IpAddr = ip.parse().map_err(|_| e.clone())?;
                    let max = bits(ip).1;
                    let len = len.map_or(Ok(max), str::parse).map_err(|_| e.clone())?;
                    if len > max {
                        return Err(e.clone());
                    }
                    t.nets.push((ip, len));
                }
            }
        }
        Ok(t)
    }

    fn trusts(&self, ip: IpAddr) -> bool {
        let (b, size) = bits(ip);
        (self.private && is_private(ip))
            || self.nets.iter().any(|(net, len)| {
                let (n, net_size) = bits(*net);
                net_size == size && (*len == 0 || (b ^ n) >> (128 - u32::from(*len)) == 0)
            })
    }

    /// The address nearest to us that is not one of our proxies. With `cloudflared`, a trusted peer is
    /// the tunnel, and Cloudflare itself names the visitor.
    pub fn client_ip(&self, headers: &HeaderMap, peer: SocketAddr, cloudflared: bool) -> IpAddr {
        let peer = peer.ip().to_canonical();
        if !self.trusts(peer) {
            return peer;
        }
        if cloudflared && let Some(ip) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()).and_then(address) {
            return ip;
        }
        let lines: Vec<&str> = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok()).collect();
        if lines.is_empty() {
            let real = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).and_then(address);
            return real.unwrap_or(peer);
        }
        let mut nearest = peer;
        for entry in lines.iter().rev().flat_map(|l| l.rsplit(',')) {
            let Some(ip) = address(entry) else { break };
            nearest = ip;
            if !self.trusts(ip) {
                break;
            }
        }
        nearest
    }
}

/// `1.2.3.4`, `1.2.3.4:5678`, `2001:db8::1` or `[2001:db8::1]:5678`.
fn address(s: &str) -> Option<IpAddr> {
    let s = s.trim();
    let ip = s.parse::<IpAddr>().ok().or_else(|| s.parse::<SocketAddr>().ok().map(|a| a.ip()))?;
    Some(ip.to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trusted(list: &[&str]) -> TrustedProxies {
        TrustedProxies::parse(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    fn ip(t: &TrustedProxies, peer: &str, fwd: &[&str]) -> String {
        let mut h = HeaderMap::new();
        for f in fwd {
            h.append("x-forwarded-for", f.parse().unwrap());
        }
        t.client_ip(&h, SocketAddr::new(peer.parse().unwrap(), 1), false).to_string()
    }

    #[test]
    fn visitors_cannot_choose_their_address() {
        let t = trusted(&["private"]);
        assert_eq!(ip(&t, "8.8.8.8", &["1.1.1.1"]), "8.8.8.8", "no proxy in front");
        assert_eq!(ip(&t, "127.0.0.1", &["1.1.1.1, 8.8.8.8"]), "8.8.8.8", "nginx appends the real one");
        assert_eq!(ip(&t, "127.0.0.1", &["1.1.1.1", "8.8.8.8"]), "8.8.8.8", "as two headers");
        assert_eq!(ip(&t, "127.0.0.1", &["quatsch, 8.8.8.8"]), "8.8.8.8");
        assert_eq!(ip(&t, "127.0.0.1", &["8.8.8.8, quatsch"]), "127.0.0.1");
    }

    #[test]
    fn walks_through_several_proxies() {
        let t = trusted(&["private"]);
        assert_eq!(ip(&t, "::ffff:172.18.0.1", &["8.8.8.8, 10.0.0.2"]), "8.8.8.8");
        assert_eq!(ip(&t, "127.0.0.1", &["192.168.1.20"]), "192.168.1.20", "someone at home");
        assert_eq!(ip(&t, "127.0.0.1", &["8.8.8.8:4711"]), "8.8.8.8");
        assert_eq!(ip(&t, "::1", &["[2001:db8::7]:4711"]), "2001:db8::7");
        assert_eq!(ip(&t, "127.0.0.1", &[]), "127.0.0.1");
    }

    #[test]
    fn real_ip_only_without_forwarded_for() {
        let t = trusted(&["private"]);
        let mut h = HeaderMap::new();
        h.insert("x-real-ip", "8.8.8.8".parse().unwrap());
        let peer = |s: &str| SocketAddr::new(s.parse().unwrap(), 1);
        assert_eq!(t.client_ip(&h, peer("127.0.0.1"), false).to_string(), "8.8.8.8");
        assert_eq!(t.client_ip(&h, peer("9.9.9.9"), false).to_string(), "9.9.9.9");
        h.insert("x-forwarded-for", "7.7.7.7".parse().unwrap());
        assert_eq!(t.client_ip(&h, peer("127.0.0.1"), false).to_string(), "7.7.7.7");
    }

    #[test]
    fn cloudflare_names_the_visitor_only_when_switched_on() {
        let t = trusted(&["private"]);
        let mut h = HeaderMap::new();
        h.insert("cf-connecting-ip", "2001:db8::7".parse().unwrap());
        h.insert("x-forwarded-for", "7.7.7.7".parse().unwrap());
        let ip = |h: &HeaderMap, peer: &str, on| t.client_ip(h, SocketAddr::new(peer.parse().unwrap(), 1), on).to_string();
        assert_eq!(ip(&h, "127.0.0.1", true), "2001:db8::7");
        assert_eq!(ip(&h, "127.0.0.1", false), "7.7.7.7", "anybody could send the header");
        assert_eq!(ip(&h, "9.9.9.9", true), "9.9.9.9", "not through the tunnel");
        h.insert("cf-connecting-ip", "quatsch".parse().unwrap());
        assert_eq!(ip(&h, "127.0.0.1", true), "7.7.7.7");
    }

    #[test]
    fn networks_and_mistakes() {
        let t = trusted(&["203.0.113.0/24", "2001:db8::/32", "198.51.100.7"]);
        assert_eq!(ip(&t, "203.0.113.9", &["8.8.8.8"]), "8.8.8.8");
        assert_eq!(ip(&t, "203.0.114.9", &["8.8.8.8"]), "203.0.114.9");
        assert_eq!(ip(&t, "2001:db8:5::1", &["8.8.8.8"]), "8.8.8.8");
        assert_eq!(ip(&t, "198.51.100.7", &["8.8.8.8"]), "8.8.8.8");
        assert_eq!(ip(&t, "198.51.100.8", &["8.8.8.8"]), "198.51.100.8");
        assert_eq!(ip(&t, "127.0.0.1", &["8.8.8.8"]), "127.0.0.1", "private left out");
        assert_eq!(ip(&trusted(&["none"]), "127.0.0.1", &["8.8.8.8"]), "127.0.0.1");
        for bad in ["quatsch", "1.2.3.4/33", "1.2.3.4/x", "::1/129"] {
            assert_eq!(TrustedProxies::parse(&[bad.to_string()]), Err(bad.to_string()));
        }
    }
}
