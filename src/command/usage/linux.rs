//! Reuse the wakeups from Tokio's existing wait. A second descriptor and
//! timer per command would cost more than measuring many short groups.
use super::Cost;
use std::{
    future::poll_fn,
    io,
    mem::MaybeUninit,
    process::ExitStatus,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};
use tokio::process::Child;

struct ChildWake {
    woken: AtomicBool,
    inner: Mutex<Waker>,
}

impl Wake for ChildWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        if let Ok(inner) = self.inner.lock() {
            inner.wake_by_ref();
        }
    }
}

pub(super) async fn measured_wait(
    child: &mut Child,
) -> Option<io::Result<(ExitStatus, Option<Cost>)>> {
    let pid = child.id()?;
    let mut wait = std::pin::pin!(child.wait());
    let mut cost = None;
    let mut gate: Option<(Arc<ChildWake>, Waker)> = None;
    poll_fn(|cx| {
        let (child_wake, waker) = gate.get_or_insert_with(|| {
            let state = Arc::new(ChildWake {
                woken: AtomicBool::new(true),
                inner: Mutex::new(cx.waker().clone()),
            });
            let waker = Waker::from(state.clone());
            (state, waker)
        });
        if let Ok(mut inner) = child_wake.inner.lock()
            && !inner.will_wake(cx.waker())
        {
            *inner = cx.waker().clone();
        }
        // Only probe waitid on the first poll or after Tokio's SIGCHLD driver
        // wakes the child future. Pipe-read wakeups in select! skip the syscall.
        if cost.is_none() && child_wake.woken.swap(false, Ordering::AcqRel) {
            let Ok(observation) = peek(pid) else {
                // Leave the child to the same ordinary wait as other ABIs.
                return Poll::Ready(None);
            };
            cost = observation;
        }
        // Only this future can reap our child. If it exits between the
        // observation and this poll, its status wins and CPU may be absent.
        let mut child_cx = Context::from_waker(waker);
        wait.as_mut()
            .poll(&mut child_cx)
            .map(|result| Some(result.map(|status| (status, cost))))
    })
    .await
}

fn micros(time: libc::timeval) -> Option<u64> {
    if !(0..1_000_000).contains(&time.tv_usec) {
        return None;
    }
    u64::try_from(time.tv_sec)
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(time.tv_usec as u64)
}

// The raw Linux syscall writes the native LP64 layouts for both targets.
const _: () = {
    assert!(size_of::<libc::siginfo_t>() == 128);
    // musl reserves extra space after the last kernel field.
    assert!(size_of::<libc::rusage>() >= 144);
    assert!(std::mem::offset_of!(libc::rusage, ru_utime) == 0);
    assert!(std::mem::offset_of!(libc::rusage, ru_stime) == 16);
    assert!(std::mem::offset_of!(libc::rusage, ru_maxrss) == 32);
    assert!(std::mem::offset_of!(libc::rusage, ru_nvcsw) == 128);
};

fn peek(pid: u32) -> io::Result<Option<Cost>> {
    let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
    let mut usage = MaybeUninit::<libc::rusage>::zeroed();
    // Linux waitid has a fifth argument for rusage, unlike the libc wrapper.
    // SAFETY: Linux x86-64 and AArch64 LP64 use native libc layouts. Both
    // outputs are aligned, writable, disjoint, zero-initialized C structs
    // with integer fields. The kernel retains neither pointer. WNOWAIT
    // keeps the child waitable and WNOHANG never parks an executor thread.
    let (info, usage) = unsafe {
        let result = libc::syscall(
            libc::SYS_waitid,
            libc::P_PID as libc::c_long,
            pid as libc::c_long,
            info.as_mut_ptr(),
            (libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) as libc::c_long,
            usage.as_mut_ptr(),
        );
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        (info.assume_init(), usage.assume_init())
    };
    if info.si_signo != libc::SIGCHLD
        || !matches!(
            info.si_code,
            libc::CLD_EXITED | libc::CLD_KILLED | libc::CLD_DUMPED
        )
    {
        return Ok(None);
    }
    // SAFETY: The signal and code above identify the child-status variant.
    if unsafe { info.si_pid() } != pid as i32 {
        return Ok(None);
    }
    let total = micros(usage.ru_utime)
        .zip(micros(usage.ru_stime))
        .and_then(|(u, s)| u.checked_add(s));
    Ok(total.map(|us| Cost {
        cpu_ms: Some(us / 1000),
        cpu_us: Some(us),
        peak_rss_kib: u64::try_from(usage.ru_maxrss).ok().filter(|&n| n > 0),
        blocked: usage.ru_nvcsw > 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    use std::process::Command;

    #[test]
    fn observing_an_exit_repeatedly_preserves_the_original_wait_status() {
        let mut child = Command::new("python3")
            .args(["-IB", "-c", "data=bytearray(4<<20);raise SystemExit(19)"])
            .spawn()
            .unwrap();
        let id = child.id();
        let process = WaitId::Pid(Pid::from_raw(id as i32).unwrap());
        let observed = waitid(process, WaitIdOptions::EXITED | WaitIdOptions::NOWAIT);
        let first = peek(id);
        let again = peek(id);
        assert_eq!(child.wait().unwrap().code(), Some(19));
        assert_eq!(observed.unwrap().unwrap().exit_status(), Some(19));
        // Linux can notify the parent before the exiting task finishes
        // accounting. WNOWAIT preserves the status while CPU totals can grow.
        let micros = |cost: Cost| {
            let us = cost.cpu_us.unwrap();
            assert_eq!(cost.cpu_ms, Some(us / 1000));
            us
        };
        let first = first.unwrap().unwrap();
        assert!(first.peak_rss_kib.is_some_and(|kib| kib >= 4096));
        let before = micros(first);
        let after = micros(again.unwrap().unwrap());
        assert!(
            after >= before,
            "CPU time decreased from {before} to {after} µs"
        );
    }
}
