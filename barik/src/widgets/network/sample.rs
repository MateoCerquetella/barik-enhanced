//! Data sources for the network widget. Called from the poller thread only,
//! except `request_location_access`, which hops to the main thread.

#[cfg(target_os = "macos")]
use super::{channel_text, NOT_CONNECTED};
use super::{Path, PathStatus, WifiInfo};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Ethernet,
    Other,
}

/// Rebuilds the `NWPath` fields the Swift view model used.
///
/// `kinds` maps BSD names to interface kinds, `primary` is the interface
/// carrying the default route, `live` holds links that are up, running and
/// addressed. A tunnel (or unknown) primary interface means traffic rides on
/// whichever physical links are live, so those count as used.
pub fn build_path(kinds: &[(String, Kind)], primary: Option<&str>, live: &HashSet<String>) -> Path {
    let kind_of = |name: &str| kinds.iter().find(|(n, _)| n == name).map_or(Kind::Other, |(_, k)| *k);
    let available = |k: Kind| kinds.iter().any(|(n, kk)| *kk == k && live.contains(n));
    let (wifi_available, ethernet_available) = (available(Kind::Wifi), available(Kind::Ethernet));
    let primary = primary.filter(|p| live.contains(*p));
    let (uses_wifi, uses_ethernet) = match primary.map(kind_of) {
        Some(Kind::Wifi) => (true, false),
        Some(Kind::Ethernet) => (false, true),
        Some(Kind::Other) | None => (wifi_available, ethernet_available),
    };
    Path {
        status: if primary.is_some() { PathStatus::Satisfied } else { PathStatus::Unsatisfied },
        wifi_available,
        ethernet_available,
        uses_wifi,
        uses_ethernet,
    }
}

/// Interfaces that are up and running with an IPv4 or non-link-local IPv6 address.
pub fn live_interfaces() -> HashSet<String> {
    let mut live = HashSet::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs allocates a list that is freed below; every node is
    // read only while the list is alive.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return live;
        }
        let mut cur = head;
        while let Some(ifa) = cur.as_ref() {
            cur = ifa.ifa_next;
            let flags = ifa.ifa_flags as libc::c_int;
            let up = flags & libc::IFF_UP != 0 && flags & libc::IFF_RUNNING != 0;
            if !up || ifa.ifa_addr.is_null() {
                continue;
            }
            let usable = match (*ifa.ifa_addr).sa_family as libc::c_int {
                libc::AF_INET => true,
                libc::AF_INET6 => {
                    let a = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    let b = a.sin6_addr.s6_addr;
                    !(b[0] == 0xfe && b[1] & 0xc0 == 0x80)
                }
                _ => false,
            };
            if usable {
                live.insert(std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned());
            }
        }
        libc::freeifaddrs(head);
    }
    live
}

#[cfg(target_os = "macos")]
pub fn path() -> Path {
    let kinds = mac::interface_kinds();
    let primary = mac::primary_interface();
    build_path(&kinds, primary.as_deref(), &live_interfaces())
}

#[cfg(not(target_os = "macos"))]
pub fn path() -> Path {
    build_path(&[], None, &HashSet::new())
}

#[cfg(target_os = "macos")]
pub fn wifi_info() -> WifiInfo {
    use objc2_core_wlan::CWWiFiClient;
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: plain CoreWLAN getters; CWWiFiClient is usable off the main thread.
        unsafe {
            let client = CWWiFiClient::sharedWiFiClient();
            let Some(iface) = client.interface() else {
                return WifiInfo::no_interface();
            };
            WifiInfo {
                ssid: iface.ssid().map_or_else(|| NOT_CONNECTED.to_owned(), |s| s.to_string()),
                rssi: iface.rssiValue() as i64,
                noise: iface.noiseMeasurement() as i64,
                channel: iface.wlanChannel().map_or_else(
                    || "N/A".to_owned(),
                    |c| channel_text(c.channelNumber() as i64, c.channelBand().0 as i64),
                ),
            }
        }
    })
}

#[cfg(not(target_os = "macos"))]
pub fn wifi_info() -> WifiInfo {
    WifiInfo::no_interface()
}

/// macOS hides the SSID from apps without location access, so ask once,
/// like the Swift view model did.
#[cfg(target_os = "macos")]
pub fn request_location_access() {
    use objc2::rc::Retained;
    use objc2_core_location::CLLocationManager;
    use std::cell::OnceCell;

    thread_local! {
        static MANAGER: OnceCell<Retained<CLLocationManager>> = const { OnceCell::new() };
    }
    crate::sys::run_on_main(|| {
        MANAGER.with(|m| {
            m.get_or_init(|| {
                // SAFETY: created and kept on the main thread for the app's lifetime.
                unsafe {
                    let manager = CLLocationManager::new();
                    manager.requestWhenInUseAuthorization();
                    manager
                }
            });
        });
    });
}

#[cfg(not(target_os = "macos"))]
pub fn request_location_access() {}

#[cfg(target_os = "macos")]
mod mac {
    use super::Kind;
    use objc2_core_foundation::{CFArray, CFDictionary, CFRetained, CFString, CFType};
    use objc2_system_configuration::{
        kSCNetworkInterfaceTypeEthernet, kSCNetworkInterfaceTypeIEEE80211, SCDynamicStore, SCNetworkInterface,
    };

    pub fn interface_kinds() -> Vec<(String, Kind)> {
        // SAFETY: SCNetworkInterfaceCopyAll returns an array of SCNetworkInterface;
        // the type constants are immutable framework globals.
        let all = unsafe { CFRetained::cast_unchecked::<CFArray<SCNetworkInterface>>(SCNetworkInterface::all()) };
        let (wifi, ethernet) = unsafe { (kSCNetworkInterfaceTypeIEEE80211, kSCNetworkInterfaceTypeEthernet) };
        all.iter()
            .filter_map(|i| {
                let name = i.bsd_name()?.to_string();
                let kind = match i.interface_type() {
                    Some(t) if *t == *wifi => Kind::Wifi,
                    Some(t) if *t == *ethernet => Kind::Ethernet,
                    _ => Kind::Other,
                };
                Some((name, kind))
            })
            .collect()
    }

    /// `PrimaryInterface` of the global IPv4 (else IPv6) state.
    pub fn primary_interface() -> Option<String> {
        // SAFETY: no callout, so a null context is valid.
        let store = unsafe {
            SCDynamicStore::new(None, &CFString::from_static_str("BarikEnhanced.Network"), None, std::ptr::null_mut())
        }?;
        let field = CFString::from_static_str("PrimaryInterface");
        ["State:/Network/Global/IPv4", "State:/Network/Global/IPv6"].into_iter().find_map(|key| {
            let value = SCDynamicStore::value(Some(&store), &CFString::from_static_str(key))?;
            let dict = value.downcast::<CFDictionary>().ok()?;
            // SAFETY: SystemConfiguration state dictionaries have CFString keys.
            let dict = unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(dict) };
            dict.get(&field)?.downcast::<CFString>().ok().map(|s| s.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds() -> Vec<(String, Kind)> {
        vec![("en0".into(), Kind::Wifi), ("en5".into(), Kind::Ethernet), ("bridge0".into(), Kind::Other)]
    }

    fn live(names: &[&str]) -> HashSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn wifi_primary_uses_only_wifi() {
        let p = build_path(&kinds(), Some("en0"), &live(&["en0", "en5"]));
        assert_eq!(
            p,
            Path {
                status: PathStatus::Satisfied,
                wifi_available: true,
                ethernet_available: true,
                uses_wifi: true,
                uses_ethernet: false
            }
        );
    }

    #[test]
    fn tunnel_primary_counts_live_physical_links_as_used() {
        let p = build_path(&kinds(), Some("utun4"), &live(&["en0", "utun4"]));
        assert_eq!(p.status, PathStatus::Satisfied);
        assert!(p.uses_wifi && p.wifi_available);
        assert!(!p.ethernet_available && !p.uses_ethernet);
    }

    #[test]
    fn no_default_route_is_unsatisfied() {
        let p = build_path(&kinds(), None, &live(&["en0"]));
        assert_eq!(p.status, PathStatus::Unsatisfied);
        assert_eq!(super::super::wifi_state(&p), super::super::NetState::ConnectedWithoutInternet);
    }

    #[test]
    fn stale_primary_on_a_down_link_is_ignored() {
        let p = build_path(&kinds(), Some("en5"), &live(&[]));
        assert_eq!(p.status, PathStatus::Unsatisfied);
        assert!(!p.wifi_available && !p.ethernet_available && !p.uses_wifi && !p.uses_ethernet);
    }

    #[test]
    fn loopback_is_live() {
        let name = if cfg!(target_os = "macos") { "lo0" } else { "lo" };
        assert!(live_interfaces().contains(name));
    }
}
