use std::{io, net::Ipv4Addr, ptr};

use super::PrivateSubnet;

struct Interfaces(*mut libc::ifaddrs);

impl Drop for Interfaces {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: getifaddrs allocated this list and it has a single owner.
            unsafe { libc::freeifaddrs(self.0) };
        }
    }
}

pub(super) fn private_ipv4_subnets() -> io::Result<Vec<PrivateSubnet>> {
    let mut list = ptr::null_mut();
    // SAFETY: getifaddrs receives writable storage for one result pointer.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let owner = Interfaces(list);
    let mut current = owner.0;
    let mut result = Vec::new();
    // SAFETY: All nodes and their sockaddr data are owned by the live OS list.
    while let Some(interface) = unsafe { current.as_ref() } {
        current = interface.ifa_next;
        let required = (libc::IFF_UP | libc::IFF_BROADCAST) as libc::c_uint;
        if interface.ifa_flags & required != required {
            continue;
        }
        if let (Some(ip), Some(mask)) = (ipv4(interface.ifa_addr), ipv4(interface.ifa_netmask)) {
            let mask = u32::from(mask);
            let prefix = mask.leading_ones();
            if mask.count_ones() == prefix
                && let Some(subnet) = PrivateSubnet::new(ip, prefix as u8)
            {
                result.push(subnet);
            }
        }
    }
    Ok(result)
}

fn ipv4(address: *const libc::sockaddr) -> Option<Ipv4Addr> {
    // SAFETY: The caller passes getifaddrs records while their list is live.
    let family = unsafe { address.as_ref()?.sa_family };
    if i32::from(family) != libc::AF_INET {
        return None;
    }
    // SAFETY: An AF_INET sockaddr from getifaddrs contains sockaddr_in.
    let raw = unsafe { (*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr };
    Some(Ipv4Addr::from(raw.to_ne_bytes()))
}
