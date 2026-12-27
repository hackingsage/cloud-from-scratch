//! The few system calls that `std` doesn't have.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::time::Duration;

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

/// Watches files for us. Linux closes the watch of a file by itself when its last copy is closed.
pub(crate) struct Epoll(OwnedFd);

pub(crate) type Happened = libc::epoll_event;
pub(crate) const NOTHING: Happened = Happened { events: 0, u64: 0 };

impl Epoll {
    pub fn new() -> io::Result<Epoll> {
        let fd = check(unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) })?;
        // SAFETY: Linux has just given us this number, so nobody else owns it.
        Ok(Epoll(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn control(&self, what: libc::c_int, file: BorrowedFd, events: libc::c_int, token: u64) -> io::Result<()> {
        let mut event = Happened { events: events as u32, u64: token };
        // SAFETY: both files are open as long as they're borrowed, and `event` lives until the call returns.
        check(unsafe { libc::epoll_ctl(self.0.as_raw_fd(), what, file.as_raw_fd(), &mut event) }).map(drop)
    }

    /// From now on, `wait` reports `token` when one of the `events` happens to this file.
    pub fn add(&self, file: BorrowedFd, events: libc::c_int, token: u64) -> io::Result<()> {
        self.control(libc::EPOLL_CTL_ADD, file, events, token)
    }

    pub fn change(&self, file: BorrowedFd, events: libc::c_int, token: u64) -> io::Result<()> {
        self.control(libc::EPOLL_CTL_MOD, file, events, token)
    }

    /// Sleeps until something happens, or `longest` is over. `None` is forever.
    pub fn wait<'a>(&self, space: &'a mut [Happened], longest: Option<Duration>) -> io::Result<&'a [Happened]> {
        // Rounded up: waking up too early would mean to ask again and again until it's time.
        let millis = longest.map_or(-1, |d| d.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32);
        // SAFETY: Linux writes at most as many entries as we say, and there's space for them.
        let count = unsafe {
            libc::epoll_wait(self.0.as_raw_fd(), space.as_mut_ptr(), space.len() as i32, millis)
        };
        match check(count) {
            Ok(count) => Ok(&space[..count as usize]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(&[]),
            Err(e) => Err(e),
        }
    }
}

/// Wakes a thread that sleeps in `Epoll::wait`, from any other thread.
pub(crate) struct Doorbell(File);

impl Doorbell {
    pub fn new(epoll: &Epoll, token: u64) -> io::Result<Doorbell> {
        let fd = check(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) })?;
        // SAFETY: as above.
        let bell = Doorbell(File::from(unsafe { OwnedFd::from_raw_fd(fd) }));
        epoll.add(std::os::fd::AsFd::as_fd(&bell.0), libc::EPOLLIN, token)?;
        Ok(bell)
    }

    pub fn ring(&self) {
        // It can only fail if it has rung 2^64 - 2 times without an answer. Then it's ringing anyway.
        let _ = (&self.0).write(&1u64.to_ne_bytes());
    }

    pub fn answer(&self) {
        let _ = (&self.0).read(&mut [0; 8]);
    }
}
