//! Native host counters for portable macOS commands. All queries are
//! read-only. Foreground admission needs memory only.
use super::memory::{Memory, reclaimable};
use std::mem::{offset_of, size_of};

unsafe extern "C" {
    // <mach/mach_init.h> defines mach_task_self() as this process port.
    static mut mach_task_self_: libc::mach_port_t;
    fn mach_host_self() -> libc::mach_port_t;
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

struct Host(libc::mach_port_t);

impl Host {
    fn open() -> Option<Self> {
        // SAFETY: this obtains one send right to the current host.
        let port = unsafe { mach_host_self() };
        if port == 0 {
            return None;
        }
        Some(Self(port))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: the unique owner releases its right on every return path.
        unsafe {
            mach_port_deallocate(mach_task_self_, self.0);
        }
    }
}

/// # Safety
/// The requested MIB must produce a valid representation of T.
unsafe fn read<T>(mut mib: [libc::c_int; 2], out: &mut T) -> bool {
    let mut len = size_of::<T>();
    // SAFETY: the kernel receives the exact writable length of out and the
    // requested value has its ABI type. A null new value prevents writes.
    let result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (out as *mut T).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    result == 0 && len == size_of::<T>()
}

fn physical() -> Option<u64> {
    static BYTES: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| {
        let mut bytes = 0u64;
        // SAFETY: HW_MEMSIZE returns a uint64_t.
        let ok = unsafe { read([libc::CTL_HW, libc::HW_MEMSIZE], &mut bytes) };
        (ok && bytes > 0).then_some(bytes)
    })
}

fn pages() -> Option<libc::vm_statistics64> {
    let host = Host::open()?;
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: vm_statistics64 has integer fields. Zeroing makes any suffix
    // omitted by an older kernel initialized. Mach counts integer_t words.
    let (result, stats) = unsafe {
        let mut stats = std::mem::zeroed::<libc::vm_statistics64>();
        let result = libc::host_statistics64(
            host.0,
            libc::HOST_VM_INFO64,
            (&raw mut stats).cast(),
            &mut count,
        );
        (result, stats)
    };
    let required =
        offset_of!(libc::vm_statistics64, external_page_count) + size_of::<libc::natural_t>();
    (result == libc::KERN_SUCCESS
        && count <= libc::HOST_VM_INFO64_COUNT
        && count as usize * size_of::<libc::integer_t>() >= required)
        .then_some(stats)
}

pub(super) fn memory() -> Memory {
    let total = physical();
    let available = pages().and_then(|vm| {
        let pages = reclaimable(
            vm.free_count,
            vm.speculative_count,
            vm.inactive_count,
            vm.external_page_count,
        );
        static PAGE_SIZE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let page_size = *PAGE_SIZE.get_or_init(|| rustix::param::page_size() as u64);
        let bytes = pages.checked_mul(page_size)?;
        Some(bytes.min(total.unwrap_or(u64::MAX)))
    });
    Memory { total, available }
}

pub(super) fn ticks() -> Option<(u64, u64)> {
    let host = Host::open()?;
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    let mut stats = libc::host_cpu_load_info {
        cpu_ticks: [0; libc::CPU_STATE_MAX as usize],
    };
    // SAFETY: the count is in integer_t words, sized for host_cpu_load_info.
    let result = unsafe {
        libc::host_statistics(
            host.0,
            libc::HOST_CPU_LOAD_INFO,
            (&raw mut stats).cast(),
            &mut count,
        )
    };
    if result != libc::KERN_SUCCESS || count != libc::HOST_CPU_LOAD_INFO_COUNT {
        return None;
    }
    let idle = stats.cpu_ticks[libc::CPU_STATE_IDLE as usize];
    Some((
        stats.cpu_ticks.into_iter().map(u64::from).sum(),
        u64::from(idle),
    ))
}

pub(super) fn load() -> Option<f64> {
    let mut one = 0.;
    // SAFETY: getloadavg may write one double to the supplied pointer.
    let count = unsafe { libc::getloadavg(&mut one, 1) };
    (count == 1 && one.is_finite() && one >= 0.).then_some(one)
}

pub(super) fn uptime() -> Option<u64> {
    let mut boot = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    // SAFETY: KERN_BOOTTIME returns a timeval.
    if !unsafe { read([libc::CTL_KERN, libc::KERN_BOOTTIME], &mut boot) } {
        return None;
    }
    super::now().checked_sub(boot.tv_sec.try_into().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_host_counters_are_readable() {
        let (total, idle) = ticks().unwrap();
        assert!(total >= idle && total > 0);
        assert!(load().is_some());
        assert!(uptime().is_some());
        let sample = memory();
        assert!(sample.available.unwrap() <= sample.total.unwrap());
    }
}
