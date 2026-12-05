use std::{
    io,
    mem::{MaybeUninit, size_of},
    net::Ipv4Addr,
    ptr,
};

use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA},
    NetworkManagement::{
        IpHelper::{
            GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_FRIENDLY_NAME,
            GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{AF_INET, IpDadStatePreferred, SOCKADDR_IN},
};

use super::PrivateSubnet;

pub(super) fn private_ipv4_subnets() -> io::Result<Vec<PrivateSubnet>> {
    let flags = GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_SKIP_FRIENDLY_NAME;
    let mut bytes = 15_360u32;
    for _ in 0..3 {
        let mut buffer = vec![
            MaybeUninit::<IP_ADAPTER_ADDRESSES_LH>::uninit();
            (bytes as usize).div_ceil(size_of::<IP_ADAPTER_ADDRESSES_LH>())
        ];
        let head = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: The aligned buffer owns at least bytes bytes and size is writable.
        // The API uses the buffer only during this call.
        match unsafe {
            GetAdaptersAddresses(u32::from(AF_INET), flags, ptr::null(), head, &mut bytes)
        } {
            0 => {
                let mut result = Vec::new();
                let mut current = head;
                // SAFETY: On success the adapter and unicast lists are initialized in buffer.
                // We read them only while the buffer is live and never move their contents.
                while let Some(interface) = unsafe { current.as_ref() } {
                    current = interface.Next;
                    if interface.OperStatus != IfOperStatusUp || interface.IfType == IF_TYPE_TUNNEL
                    {
                        continue;
                    }
                    let mut unicast = interface.FirstUnicastAddress;
                    // SAFETY: This is a member of the live returned adapter list.
                    while let Some(entry) = unsafe { unicast.as_ref() } {
                        unicast = entry.Next;
                        let address = entry.Address;
                        if entry.DadState != IpDadStatePreferred
                            || address.lpSockaddr.is_null()
                            || address.iSockaddrLength < size_of::<SOCKADDR_IN>() as i32
                        {
                            continue;
                        }
                        // SAFETY: The pointer belongs to this unicast entry, has the checked
                        // length, and AF_INET was requested. Confirm the family before reading.
                        let raw = unsafe { &*address.lpSockaddr.cast::<SOCKADDR_IN>() };
                        if raw.sin_family != AF_INET {
                            continue;
                        }
                        // SAFETY: The four-byte IPv4 field is the active address layout.
                        let raw = unsafe { raw.sin_addr.S_un.S_addr };
                        if let Some(subnet) = PrivateSubnet::new(
                            Ipv4Addr::from(raw.to_ne_bytes()),
                            entry.OnLinkPrefixLength,
                        ) {
                            result.push(subnet);
                        }
                    }
                }
                return Ok(result);
            }
            ERROR_NO_DATA => return Ok(Vec::new()),
            ERROR_BUFFER_OVERFLOW if bytes > 0 && bytes <= 1024 * 1024 => {}
            error => return Err(io::Error::from_raw_os_error(error as i32)),
        }
    }
    Err(io::Error::other(
        "network interfaces changed during enumeration",
    ))
}
