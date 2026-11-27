//! Which addresses Reelwright will dial.
//!
//! A helper is reached on a private network: the same local network, or a
//! private network the owner runs between their computers (Tailscale,
//! WireGuard, a company VPN; see docs/REMOTE.md). So the rule is an
//! allowed-ranges policy on the address that is actually dialed:
//!
//! - allowed: the private IPv4 ranges (10/8, 172.16/12, 192.168/16), the
//!   link-local range (169.254/16) and the shared range private networks such
//!   as Tailscale use (100.64/10);
//! - refused unless the owner explicitly allows that one helper: every public
//!   address;
//! - always refused: loopback, and addresses that are not a single computer
//!   (unspecified, broadcast, multicast); and, as a best-effort check, this
//!   computer's own LAN address (`is_own_address`).
//!
//! The policy is applied to the literal address after any name has been
//! resolved, and again before every dial. A saved helper's address is a
//! literal IPv4 address, so the address that was checked is the address
//! OpenSSH is given; no name is resolved at dial time.
//!
//! What this does not promise: that the address is on the same physical
//! network. A private address can be routed through a VPN, and that is
//! allowed on purpose.

use crate::error::{BridgeError, Result};
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressClass {
    /// 10/8, 172.16/12, 192.168/16 or 169.254/16.
    Private,
    /// 100.64/10, the shared range overlay private networks hand out.
    PrivateOverlay,
    /// Anything a computer on the internet could own.
    Public,
    /// 127/8.
    ThisComputer,
    /// Not one computer: unspecified, broadcast or multicast.
    NotAHost,
}

pub fn classify(ip: Ipv4Addr) -> AddressClass {
    let [a, b, ..] = ip.octets();
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || a == 0 || a >= 240 {
        AddressClass::NotAHost
    } else if ip.is_loopback() {
        AddressClass::ThisComputer
    } else if ip.is_private() || ip.is_link_local() {
        AddressClass::Private
    } else if a == 100 && (64..128).contains(&b) {
        AddressClass::PrivateOverlay
    } else {
        AddressClass::Public
    }
}

/// Whether `ip` may be dialed. `allow_public` is the owner's explicit choice
/// for this one helper.
pub fn check(ip: Ipv4Addr, allow_public: bool) -> Result<()> {
    match classify(ip) {
        AddressClass::Private | AddressClass::PrivateOverlay => Ok(()),
        AddressClass::Public if allow_public => Ok(()),
        AddressClass::Public => Err(BridgeError::invalid(
            format!("{ip} is an address on the public internet. Reelwright connects to helpers on a private network: your own network, or a private network such as Tailscale or a VPN."),
            "Use the helper's private address. If you really mean to reach it over the public internet, turn on \"Allow a public address\" for this helper.",
        )),
        AddressClass::ThisComputer => Err(BridgeError::invalid(
            format!("{ip} is this computer."),
            "Enter the address of another computer. This one already does the work by default.",
        )),
        AddressClass::NotAHost => Err(BridgeError::invalid(
            format!("{ip} isn't the address of one computer."),
            "Enter the helper's own address, for example 192.168.1.20.",
        )),
    }
}

/// Whether `ip` is an address of this computer's own network interfaces.
/// Asked of the operating system's routing: a UDP socket "connected" to an
/// address (which sends nothing) is given the local address that would be
/// used to reach it, and for one of this computer's own addresses that is
/// the address itself.
///
/// **Best effort.** It checks the source address the operating system picks
/// right now, not every interface, and when the question cannot be asked at
/// all (no route, no network) it answers no and the dial is allowed.
pub fn is_own_address(ip: Ipv4Addr) -> bool {
    std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|socket| {
            socket.connect((ip, 9))?;
            socket.local_addr()
        })
        .is_ok_and(|local| local.ip() == std::net::IpAddr::V4(ip))
}
/// A helper is another computer. This computer's own LAN address is in a
/// private range and would pass `check`, so it is refused here.
pub fn refuse_own_address(ip: Ipv4Addr) -> Result<()> {
    if is_own_address(ip) {
        return Err(BridgeError::invalid(
            format!("{ip} is this computer's own address."),
            "Enter the address of another computer. This one already does the work by default.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    #[test]
    fn this_computers_own_lan_address_is_not_a_helper() {
        // The address this computer would use to reach its own network.
        let own = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .and_then(|socket| {
                socket.connect((Ipv4Addr::new(10, 255, 255, 254), 9))?;
                socket.local_addr()
            })
            .ok()
            .and_then(|local| match local.ip() {
                std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
                _ => None,
            });
        if let Some(own) = own {
            assert!(is_own_address(own), "{own}");
            assert_eq!(refuse_own_address(own).unwrap_err().kind, ErrorKind::InvalidInput);
        }
        for other in ["192.168.254.253", "10.255.255.254", "100.100.100.100"] {
            let ip: Ipv4Addr = other.parse().unwrap();
            if Some(ip) != own {
                assert!(refuse_own_address(ip).is_ok(), "{other}");
            }
        }
    }

    #[test]
    fn private_ranges_are_allowed_and_public_ones_need_the_owners_word() {
        let ip = |text: &str| text.parse::<Ipv4Addr>().unwrap();
        for private in ["10.0.0.5", "10.255.255.254", "172.16.0.1", "172.31.255.254", "192.168.1.56", "169.254.10.20"] {
            assert_eq!(classify(ip(private)), AddressClass::Private, "{private}");
            assert!(check(ip(private), false).is_ok(), "{private}");
        }
        // Tailscale and other overlays hand out 100.64.0.0/10.
        for overlay in ["100.64.0.1", "100.100.50.2", "100.127.255.254"] {
            assert_eq!(classify(ip(overlay)), AddressClass::PrivateOverlay, "{overlay}");
            assert!(check(ip(overlay), false).is_ok(), "{overlay}");
        }
        // Just outside each range is public.
        for public in ["8.8.8.8", "100.63.255.255", "100.128.0.1", "172.15.255.255", "172.32.0.1", "192.167.1.1", "192.169.1.1", "11.0.0.1", "192.0.2.50", "203.0.113.9"] {
            assert_eq!(classify(ip(public)), AddressClass::Public, "{public}");
            assert_eq!(check(ip(public), false).unwrap_err().kind, ErrorKind::InvalidInput, "{public}");
            assert!(check(ip(public), true).is_ok(), "{public} with the owner's explicit allowance");
        }
        // Never dialed, whatever was allowed.
        for never in ["127.0.0.1", "127.9.9.9", "0.0.0.0", "255.255.255.255", "224.0.0.251", "240.0.0.1"] {
            assert!(check(ip(never), true).is_err(), "{never}");
            assert!(check(ip(never), false).is_err(), "{never}");
        }
    }
}
