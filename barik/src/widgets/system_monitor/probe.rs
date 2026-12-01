//! Raw system counters. Direct mach/sysctl/getifaddrs calls, no subprocess,
//! except `ps` for the top-process list (popup only).

use super::stats::{CpuTicks, Memory, NetCounters, TopProcess};

#[cfg(target_os = "macos")]
pub use mac::*;

#[cfg(not(target_os = "macos"))]
pub use fallback::*;

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::widgets::system_monitor::stats::{memory as memory_from_pages, parse_ps, tracked_interface};
    use std::ffi::CStr;
    use std::mem::size_of;
    use std::time::Duration;

    // libc marks these deprecated in favor of the `mach2` crate; the symbols
    // live in libSystem, so declaring them avoids a new dependency.
    extern "C" {
        fn mach_host_self() -> libc::mach_port_t;
        static mach_task_self_: libc::mach_port_t;
    }

    pub fn cpu_ticks() -> Option<Vec<CpuTicks>> {
        let mut ncpu: libc::natural_t = 0;
        let mut info: libc::processor_info_array_t = std::ptr::null_mut();
        let mut count: libc::mach_msg_type_number_t = 0;
        // SAFETY: out-params are valid; the kernel-allocated array is read
        // within its reported length and released with vm_deallocate.
        unsafe {
            let kr = libc::host_processor_info(
                mach_host_self(),
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut ncpu,
                &mut info,
                &mut count,
            );
            if kr != libc::KERN_SUCCESS || info.is_null() {
                return None;
            }
            let loads = std::slice::from_raw_parts(info as *const libc::processor_cpu_load_info, ncpu as usize);
            let ticks: Vec<CpuTicks> = loads
                .iter()
                .map(|l| {
                    [
                        l.cpu_ticks[libc::CPU_STATE_USER as usize],
                        l.cpu_ticks[libc::CPU_STATE_SYSTEM as usize],
                        l.cpu_ticks[libc::CPU_STATE_IDLE as usize],
                        l.cpu_ticks[libc::CPU_STATE_NICE as usize],
                    ]
                })
                .collect();
            libc::vm_deallocate(
                mach_task_self_,
                info as libc::vm_address_t,
                count as libc::vm_size_t * size_of::<libc::integer_t>() as libc::vm_size_t,
            );
            (!ticks.is_empty()).then_some(ticks)
        }
    }

    pub fn memory() -> Option<Memory> {
        // SAFETY: zeroed POD out-structs sized by the count we pass.
        unsafe {
            let mut vm: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            let kr = libc::host_statistics64(
                mach_host_self(),
                libc::HOST_VM_INFO64,
                &mut vm as *mut libc::vm_statistics64 as libc::host_info64_t,
                &mut count,
            );
            if kr != libc::KERN_SUCCESS {
                return None;
            }
            let mut total: u64 = 0;
            let mut len = size_of::<u64>();
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                &mut total as *mut u64 as *mut libc::c_void,
                &mut len,
                std::ptr::null_mut(),
                0,
            );
            let page = libc::vm_page_size as u64;
            let (active, wired, compressed) = (vm.active_count, vm.wire_count, vm.compressor_page_count);
            Some(memory_from_pages(total, page, active as u64, wired as u64, compressed as u64))
        }
    }

    pub fn net_counters() -> Option<NetCounters> {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: the list is walked while alive and freed exactly once.
        unsafe {
            if libc::getifaddrs(&mut head) != 0 {
                return None;
            }
            let mut out = NetCounters::new();
            let mut cur = head;
            while !cur.is_null() {
                let ifa = &*cur;
                // Only AF_LINK entries carry an `if_data` block.
                let link = !ifa.ifa_addr.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_LINK;
                if link && !ifa.ifa_data.is_null() && !ifa.ifa_name.is_null() {
                    let name = CStr::from_ptr(ifa.ifa_name).to_string_lossy();
                    if tracked_interface(&name) {
                        let d = &*(ifa.ifa_data as *const libc::if_data);
                        out.insert(name.into_owned(), (d.ifi_ibytes, d.ifi_obytes));
                    }
                }
                cur = ifa.ifa_next;
            }
            libc::freeifaddrs(head);
            Some(out)
        }
    }

    pub fn processes() -> Vec<TopProcess> {
        crate::cmd::stdout("/bin/ps", &["-Aceo", "pid=,pcpu=,rss=,comm="], Duration::from_secs(3))
            .map(|out| parse_ps(&String::from_utf8_lossy(&out), std::process::id() as i32))
            .unwrap_or_default()
    }
}

#[cfg(not(target_os = "macos"))]
mod fallback {
    use super::*;

    pub fn cpu_ticks() -> Option<Vec<CpuTicks>> {
        None
    }

    pub fn memory() -> Option<Memory> {
        None
    }

    pub fn net_counters() -> Option<NetCounters> {
        None
    }

    pub fn processes() -> Vec<TopProcess> {
        Vec::new()
    }
}
