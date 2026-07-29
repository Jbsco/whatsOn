/*******************************************************************************
 *  Management-network fence (#66) - OPTIONAL CIDR allowlist for the
 *  mutating API surface
 *
 *  `app.management_networks` lists the networks from which the mutating
 *  endpoints (config API, apply, schedule refresh, queue mutations) are
 *  reachable at all. It is a REACHABILITY fence, not an identity
 *  mechanism: account auth (#70) is the preferred enforcement for this
 *  deployment — self-auth and admin clients share the same local
 *  networks, so a network split cannot separate them. The fence exists
 *  for topologies that can use it (guest zones, future exposure) and as
 *  defense-in-depth once #70 lands; on this deployment it stays unset.
 *
 *  Lockout safety, by construction:
 *    - empty / absent list (the default) = fence off, everything open —
 *      upgrades never lock anyone out
 *    - loopback always passes — the server console can always fix a bad
 *      allowlist
 *    - watch endpoints never route through this middleware, so viewing
 *      cannot be lost to a misconfiguration
 ******************************************************************************/

use axum::{
    extract::{ConnectInfo, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use std::net::{IpAddr, SocketAddr};

use super::AppState;

/// Parse an allowlist entry: "192.168.1.0/24", bare "10.8.0.5" (host route),
/// or IPv6 equivalents. None = unparseable (never matches; warned at start).
fn parse_cidr(entry: &str) -> Option<(IpAddr, u32)> {
    match entry.split_once('/') {
        Some((net, prefix)) => {
            let net: IpAddr = net.trim().parse().ok()?;
            let prefix: u32 = prefix.trim().parse().ok()?;
            let max = if net.is_ipv4() { 32 } else { 128 };
            (prefix <= max).then_some((net, prefix))
        }
        None => {
            let net: IpAddr = entry.trim().parse().ok()?;
            let prefix = if net.is_ipv4() { 32 } else { 128 };
            Some((net, prefix))
        }
    }
}

/// True when `entry` is a valid CIDR / bare IP (startup validation).
pub(crate) fn entry_is_valid(entry: &str) -> bool {
    parse_cidr(entry).is_some()
}

/// Does `ip` fall inside `entry`? Address-family mismatch never matches.
fn cidr_match(ip: IpAddr, entry: &str) -> bool {
    let Some((net, prefix)) = parse_cidr(entry) else {
        return false;
    };
    match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => {
            let shift = 32 - prefix;
            shift == 32 || (u32::from(ip) >> shift) == (u32::from(net) >> shift)
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) => {
            let shift = 128 - prefix;
            shift == 128 || (u128::from(ip) >> shift) == (u128::from(net) >> shift)
        }
        _ => false,
    }
}

/// The fence verdict for a client address.
pub(crate) fn management_allows(ip: IpAddr, networks: &[String]) -> bool {
    if networks.is_empty() {
        return true; // fence not configured
    }
    if ip.is_loopback() {
        return true; // console access can always fix the allowlist
    }
    networks.iter().any(|n| cidr_match(ip, n))
}

/// Middleware for the mutating sub-router: 403 outside
/// `management_networks` (when the fence is configured at all).
pub(crate) async fn management_gate(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    if management_allows(addr.ip(), &state.config.app.management_networks) {
        next.run(req).await
    } else {
        (
            StatusCode::FORBIDDEN,
            "management network required (config: app.management_networks)",
        )
            .into_response()
    }
}

/// GET /api/admin/check — the UI's probe for tab visibility. Always 200;
/// the body carries the verdict (hiding tabs reflects the fence, which
/// lives on the mutating routes). The endpoint name stays accurate under
/// #70: the QUESTION is "is this client admin?"; only the answer's source
/// changes (network fence today, session role at #70).
pub(crate) async fn admin_check(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
) -> Json<serde_json::Value> {
    let admin = management_allows(addr.ip(), &state.config.app.management_networks);
    Json(serde_json::json!({ "admin": admin }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn test_cidr_v4_prefix_match() {
        assert!(cidr_match(ip("192.168.1.42"), "192.168.1.0/24"));
        assert!(!cidr_match(ip("192.168.2.42"), "192.168.1.0/24"));
        assert!(cidr_match(ip("10.99.7.1"), "10.0.0.0/8"));
        assert!(cidr_match(ip("8.8.8.8"), "0.0.0.0/0"));
    }

    #[test]
    fn test_cidr_bare_ip_is_host_route() {
        assert!(cidr_match(ip("10.8.0.5"), "10.8.0.5"));
        assert!(!cidr_match(ip("10.8.0.6"), "10.8.0.5"));
    }

    #[test]
    fn test_cidr_v6() {
        assert!(cidr_match(ip("fd00::1234"), "fd00::/8"));
        assert!(!cidr_match(ip("fe80::1"), "fd00::/8"));
        assert!(cidr_match(ip("::1"), "::1"));
    }

    #[test]
    fn test_family_mismatch_never_matches() {
        assert!(!cidr_match(ip("192.168.1.1"), "fd00::/8"));
        assert!(!cidr_match(ip("fd00::1"), "192.168.1.0/24"));
    }

    #[test]
    fn test_invalid_entries_never_match_and_flag_invalid() {
        for bad in ["not-a-net", "192.168.1.0/33", "fd00::/129", "10.0.0/8"] {
            assert!(!cidr_match(ip("192.168.1.1"), bad), "{bad}");
            assert!(!entry_is_valid(bad), "{bad}");
        }
        assert!(entry_is_valid("192.168.1.0/24"));
        assert!(entry_is_valid("10.8.0.5"));
    }

    #[test]
    fn test_empty_allowlist_is_fence_off() {
        assert!(management_allows(ip("203.0.113.9"), &[]));
    }

    #[test]
    fn test_loopback_always_passes_when_fenced() {
        let nets = vec!["192.168.1.0/24".to_string()];
        assert!(management_allows(ip("127.0.0.1"), &nets));
        assert!(management_allows(ip("::1"), &nets));
        assert!(management_allows(ip("192.168.1.10"), &nets));
        assert!(!management_allows(ip("203.0.113.9"), &nets));
    }
}
