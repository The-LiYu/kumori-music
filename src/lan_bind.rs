//! Local router-port-forward setup hint. This module never opens a socket or
//! changes the adapter or router settings. Ambiguity always leaves the hint blank.

use std::net::Ipv4Addr;

#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
struct Address {
    ip: Ipv4Addr,
    prefix_len: u8,
    preferred: bool,
}

#[cfg(any(windows, test))]
struct Adapter {
    index: u32,
    physical_and_connected: bool,
    gateways: Vec<Ipv4Addr>,
    addresses: Vec<Address>,
}

/// Prefill only an unambiguous installed LAN address, and only in Router mode.
/// Call on mode entry/refresh rather than per frame. Same-PC forwarders use
/// loopback; VPN mode must remain explicit because its own selection differs.
pub(crate) fn router_ip() -> Option<Ipv4Addr> {
    #[cfg(windows)]
    {
        unique_address(windows_adapters::read()?)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(any(windows, test))]
fn on_link_gateway(local: Address, gateway: Ipv4Addr) -> bool {
    // No /0 catch-all or /32 that cannot have an on-link next hop.
    if !(1..=31).contains(&local.prefix_len)
        || !local.ip.is_private()
        || !gateway.is_private()
        || !local.preferred
        || gateway == local.ip
    {
        return false;
    }
    let local_ip = local.ip.to_bits();
    let gateway_ip = gateway.to_bits();
    let mask = u32::MAX << (32 - local.prefix_len);
    let regular_host = |bits| (bits & !mask) != 0 && (bits & !mask) != !mask;
    (local_ip & mask) == (gateway_ip & mask)
        && (local.prefix_len == 31 || (regular_host(local_ip) && regular_host(gateway_ip)))
}

#[cfg(any(windows, test))]
fn unique_address(adapters: impl IntoIterator<Item = Adapter>) -> Option<Ipv4Addr> {
    let mut found = None;
    for adapter in adapters {
        if !adapter.physical_and_connected || adapter.index == 0 {
            continue;
        }
        for addr in adapter.addresses {
            if !adapter.gateways.iter().any(|&gw| on_link_gateway(addr, gw)) {
                continue;
            }
            let candidate = (adapter.index, addr.ip);
            if found.is_some_and(|current| current != candidate) {
                return None;
            }
            found = Some(candidate);
        }
    }
    found.map(|(_, ip)| ip)
}

#[cfg(windows)]
mod windows_adapters {
    use super::{Adapter, Address};
    use std::{
        mem::{align_of, size_of},
        net::Ipv4Addr,
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR},
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_FRIENDLY_NAME, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
                GetIfEntry2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
                IP_ADAPTER_GATEWAY_ADDRESS_LH, IP_ADAPTER_UNICAST_ADDRESS_LH, MIB_IF_ROW2,
            },
            Ndis::{
                IfOperStatusUp, MediaConnectStateConnected, NET_IF_ADMIN_STATUS_UP,
                TUNNEL_TYPE_NONE,
            },
        },
        Networking::WinSock::{AF_INET, IpDadStatePreferred, SOCKADDR_IN, SOCKET_ADDRESS},
    };

    // MIB_IF_ROW2.InterfaceAndOperStatusFlags uses the published BOOLEAN :1 order.
    const HARDWARE_INTERFACE: u8 = 1 << 0;
    const FILTER_INTERFACE: u8 = 1 << 1;
    const UNAVAILABLE_FLAGS: u8 = (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 7);
    const INITIAL_BUFFER_BYTES: usize = 15 * 1024;
    const MAX_BUFFER_BYTES: usize = 1024 * 1024;

    fn physical_interface(adapter: &IP_ADAPTER_ADDRESSES_LH, index: u32) -> bool {
        if !matches!(adapter.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
            || adapter.OperStatus != IfOperStatusUp
            || adapter.TunnelType != TUNNEL_TYPE_NONE
        {
            return false;
        }
        let mut row = MIB_IF_ROW2 {
            InterfaceIndex: index,
            ..Default::default()
        };
        // SAFETY: row is a writable MIB_IF_ROW2 with the published interface index.
        if unsafe { GetIfEntry2(&mut row) } != NO_ERROR {
            return false;
        }
        let flags = row.InterfaceAndOperStatusFlags._bitfield;
        row.Type == adapter.IfType
            && row.TunnelType == TUNNEL_TYPE_NONE
            && row.AdminStatus == NET_IF_ADMIN_STATUS_UP
            && row.OperStatus == IfOperStatusUp
            && row.MediaConnectState == MediaConnectStateConnected
            && (flags & (HARDWARE_INTERFACE | FILTER_INTERFACE | UNAVAILABLE_FLAGS))
                == HARDWARE_INTERFACE
    }

    // The list is produced by the OS from local configuration. Still verify
    // lengths, alignment, and lifetime against the caller-owned snapshot.
    unsafe fn record<T>(buffer: &[u64], node: *const T) -> Option<&T> {
        let start = buffer.as_ptr().addr();
        let address = node.addr();
        let offset = address.checked_sub(start)?;
        if address % align_of::<T>() != 0
            || offset.checked_add(size_of::<T>())? > std::mem::size_of_val(buffer)
        {
            return None;
        }
        // SAFETY: caller must use only the actual FFI record type at this offset.
        // Bounds/alignment above and shared borrow ensure a snapshot outlives it.
        Some(unsafe { &*buffer.as_ptr().cast::<u8>().add(offset).cast::<T>() })
    }

    fn ip4(buffer: &[u64], addr: SOCKET_ADDRESS) -> Option<Ipv4Addr> {
        if addr.iSockaddrLength < size_of::<SOCKADDR_IN>() as i32 {
            return None;
        }
        // SAFETY: the address and size came from an IP Helper SOCKET_ADDRESS.
        // SOCKADDR_IN contains only integer fields and we check the family.
        let addr = unsafe { record(buffer, addr.lpSockaddr.cast::<SOCKADDR_IN>()) }?;
        if addr.sin_family != AF_INET {
            return None;
        }
        // SAFETY: both union representations describe all four initialized bytes.
        let raw = unsafe { addr.sin_addr.S_un.S_un_b };
        Some(Ipv4Addr::new(raw.s_b1, raw.s_b2, raw.s_b3, raw.s_b4))
    }

    fn collect(
        buffer: &[u64],
        mut current: *const IP_ADAPTER_ADDRESSES_LH,
    ) -> Option<Vec<Adapter>> {
        let mut adapters = Vec::new();
        let max_records = std::mem::size_of_val(buffer) / size_of::<u64>();
        for _ in 0..max_records {
            if current.is_null() {
                return Some(adapters);
            }
            // SAFETY: the head and every Next pointer come from the documented
            // GetAdaptersAddresses result; record() checks range and alignment.
            let a = unsafe { record(buffer, current) }?;
            let header = unsafe { a.Anonymous1.Anonymous };
            if (header.Length as usize) < size_of::<IP_ADAPTER_ADDRESSES_LH>() {
                return None;
            }
            current = a.Next;
            if header.IfIndex == 0 || !physical_interface(a, header.IfIndex) {
                continue;
            }
            let mut gateways = Vec::new();
            let mut gateway: *const IP_ADAPTER_GATEWAY_ADDRESS_LH = a.FirstGatewayAddress;
            for _ in 0..max_records {
                if gateway.is_null() {
                    break;
                }
                // SAFETY: this is the snapshot's gateway list with checked bounds.
                let ga = unsafe { record(buffer, gateway) }?;
                if let Some(ip) = ip4(buffer, ga.Address) {
                    gateways.push(ip);
                }
                gateway = ga.Next;
            }
            if !gateway.is_null() {
                return None;
            }
            if gateways.is_empty() {
                continue;
            }
            let mut addresses = Vec::new();
            let mut unicast: *const IP_ADAPTER_UNICAST_ADDRESS_LH = a.FirstUnicastAddress;
            for _ in 0..max_records {
                if unicast.is_null() {
                    break;
                }
                // SAFETY: this is the snapshot's unicast list with checked bounds.
                let ua = unsafe { record(buffer, unicast) }?;
                if let Some(ip) = ip4(buffer, ua.Address) {
                    addresses.push(Address {
                        ip,
                        prefix_len: ua.OnLinkPrefixLength,
                        preferred: ua.DadState == IpDadStatePreferred && ua.PreferredLifetime != 0,
                    });
                }
                unicast = ua.Next;
            }
            if !unicast.is_null() {
                return None;
            }
            adapters.push(Adapter {
                index: header.IfIndex,
                physical_and_connected: true,
                gateways,
                addresses,
            });
        }
        None
    }

    pub(super) fn read() -> Option<Vec<Adapter>> {
        // Windows recommends a 15 KB aligned initial buffer, after which an
        // interface hotplug can race the sizing call. Retry within a strict cap.
        let mut bytes = INITIAL_BUFFER_BYTES;
        let flags = GAA_FLAG_INCLUDE_GATEWAYS
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_DNS_SERVER
            | GAA_FLAG_SKIP_FRIENDLY_NAME
            | GAA_FLAG_SKIP_MULTICAST;
        for _ in 0..3 {
            let mut buffer = vec![0u64; bytes.div_ceil(size_of::<u64>())];
            let mut supplied = std::mem::size_of_val(buffer.as_slice()) as u32;
            let start = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            // SAFETY: buffer is aligned and writable for supplied bytes.
            let status = unsafe {
                GetAdaptersAddresses(AF_INET as u32, flags, ptr::null(), start, &mut supplied)
            };
            match status {
                NO_ERROR => return collect(&buffer, start),
                ERROR_BUFFER_OVERFLOW
                    if (bytes + 1..=MAX_BUFFER_BYTES).contains(&(supplied as usize)) =>
                {
                    bytes = supplied as usize;
                }
                _ => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    fn addr(s: &str, prefix_len: u8) -> Address {
        Address {
            ip: ip(s),
            prefix_len,
            preferred: true,
        }
    }

    fn adapter(index: u32, gateway: &str, addresses: Vec<Address>) -> Adapter {
        Adapter {
            index,
            physical_and_connected: true,
            gateways: vec![ip(gateway)],
            addresses,
        }
    }

    #[test]
    fn uses_only_preferred_address_near_gateway_and_dedups() {
        let mut deprecated = addr("192.168.1.77", 24);
        deprecated.preferred = false;
        assert_eq!(
            unique_address([adapter(
                14,
                "192.168.1.1",
                vec![
                    addr("192.168.1.20", 24),
                    addr("192.168.2.20", 24),
                    addr("192.168.1.20", 24),
                    deprecated,
                ]
            )]),
            Some(ip("192.168.1.20"))
        );
    }

    #[test]
    fn ignores_virtual_or_unplugged_overlays_even_with_private_aliases() {
        let mut virtual_card = adapter(7, "10.1.0.1", vec![addr("10.1.0.2", 24)]);
        virtual_card.physical_and_connected = false;
        assert_eq!(
            unique_address([
                virtual_card,
                adapter(14, "172.16.0.1", vec![addr("172.16.0.9", 24)])
            ]),
            Some(ip("172.16.0.9"))
        );
    }

    #[test]
    fn multiple_usable_adapters_or_multiple_usable_aliases_leave_blank() {
        assert_eq!(
            unique_address([
                adapter(10, "192.168.0.1", vec![addr("192.168.0.20", 24)]),
                adapter(13, "192.168.1.1", vec![addr("192.168.1.20", 24)]),
            ]),
            None
        );
        assert_eq!(
            unique_address([
                adapter(10, "192.168.0.1", vec![addr("192.168.0.20", 24)]),
                adapter(13, "192.168.0.1", vec![addr("192.168.0.20", 24)]),
            ]),
            None
        );
        assert_eq!(
            unique_address([adapter(
                10,
                "192.168.0.1",
                vec![addr("192.168.0.20", 24), addr("192.168.0.22", 24)]
            ),]),
            None
        );
    }

    #[test]
    fn fails_closed_for_fake_ip_cgnat_linklocal_loopback_and_no_gateway() {
        for (local, gw) in [
            ("198.18.0.2", "198.18.0.1"),
            ("100.64.0.2", "100.64.0.1"),
            ("169.254.3.2", "169.254.3.1"),
            ("127.0.0.2", "127.0.0.1"),
            ("172.32.0.2", "172.32.0.1"),
            ("0.0.0.0", "0.0.0.0"),
            ("192.168.1.2", "192.168.2.1"),
            ("192.168.1.2", "192.168.1.2"),
            ("192.168.1.0", "192.168.1.1"),
            ("192.168.1.2", "192.168.1.255"),
        ] {
            assert_eq!(
                unique_address([adapter(3, gw, vec![addr(local, 24)])]),
                None,
                "{local}"
            );
        }
        let mut no_gateway = adapter(3, "10.0.0.1", vec![addr("10.0.0.7", 24)]);
        no_gateway.gateways.clear();
        assert_eq!(unique_address([no_gateway]), None);
    }

    #[test]
    fn supports_on_link_31_bit_network_not_host_only_or_zero_prefix() {
        assert!(on_link_gateway(addr("10.0.0.0", 31), ip("10.0.0.1")));
        assert!(!on_link_gateway(addr("10.0.0.0", 32), ip("10.0.0.1")));
        assert!(!on_link_gateway(addr("10.0.0.2", 0), ip("10.0.0.1")));
    }
}
