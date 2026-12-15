//! A long log has two consumers. Neither can see the queued interior once
//! the same pipe provides a complete replacement for the live window.
use super::HALF;
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{FileType, Mode, OFlags, fstat, makedev, open},
    io::{Errno, ioctl_fionread},
    pipe::{SpliceFlags, splice},
};

fn null_sink() -> Option<OwnedFd> {
    let fd = open(
        "/dev/null",
        OFlags::WRONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::empty(),
    )
    .ok()?;
    let stat = fstat(&fd).ok()?;
    (FileType::from_raw_mode(stat.st_mode).is_char_device() && stat.st_rdev == makedev(1, 3))
        .then_some(fd)
}

// Open the sink lazily, once per stream. Unsupported pipes keep using
// ordinary reads. No other reader consumes this pipe, so a short splice
// can only leave *more* than the minimum required for a new tail.
pub(super) fn backlog<P: AsFd>() -> impl FnMut(&mut P) -> bool {
    let mut sink = None;
    move |pipe| {
        if matches!(sink, Some(None)) {
            return false;
        }
        let Ok(queued) = ioctl_fionread(&*pipe) else {
            sink = Some(None);
            return false;
        };
        // FIONREAD returns an int count for Linux pipes.
        let queued = queued as usize;
        if queued < HALF + (32 << 10) {
            return false;
        }
        let Some(fd) = sink.get_or_insert_with(null_sink).as_ref() else {
            return false;
        };
        let discard = (queued - HALF) / HALF * HALF;
        match splice(&*pipe, None, fd, None, discard, SpliceFlags::NONBLOCK) {
            Ok(n) => n > 0,
            Err(Errno::AGAIN | Errno::INTR) => false,
            Err(_) => {
                sink = Some(None);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, io::Read};

    #[test]
    fn nonblocking_drain_preserves_the_exact_pending_suffix() {
        use rustix::pipe::{PipeFlags, fcntl_setpipe_size, pipe_with};
        let (mut reader, writer) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK).unwrap();
        let _ = fcntl_setpipe_size(&writer, 128 << 10);
        let input = b"abcdefghijklmnopqrstuvwxyz!".repeat(4207);
        let n = rustix::io::write(&writer, &input).unwrap();
        drop(writer);
        let advanced = backlog()(&mut reader);
        let mut tail = Vec::new();
        File::from(reader).read_to_end(&mut tail).unwrap();
        assert_eq!(advanced, tail.len() < n);
        assert!(tail.len() >= HALF.min(n));
        assert_eq!(tail, input[n - tail.len()..n]);
    }
}
