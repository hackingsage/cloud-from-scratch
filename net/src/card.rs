//! A virtual network card. On one side is Linux, which believes that there's a cable, and on the other side we are.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::fs::OpenOptionsExt;

pub struct Card(File);

impl Card {
    // ANCHOR: open
    /// Takes over our side of a card that exists already, for example from `net-shell`. Reading and writing never wait.
    pub fn open(name: &str) -> io::Result<Card> {
        let file =
            OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open("/dev/net/tun")?;
        // SAFETY: all zeros are a valid `ifreq`.
        let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
        if name.is_empty() || name.len() >= request.ifr_name.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a card's name has 1 to 15 bytes"));
        }
        for (to, from) in request.ifr_name.iter_mut().zip(name.bytes()) {
            *to = from as libc::c_char;
        }
        // Whole Ethernet frames, and nothing in front of them
        request.ifr_ifru.ifru_flags = (libc::IFF_TAP | libc::IFF_NO_PI) as libc::c_short;
        // SAFETY: Linux reads and writes only this `ifreq`, during the call.
        if unsafe { libc::ioctl(file.as_raw_fd(), libc::TUNSETIFF, &mut request) } < 0 {
            let error = io::Error::last_os_error();
            return Err(match error.raw_os_error() {
                Some(libc::EPERM) => io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("there's no card `{name}` for us here. Start the program inside of net-shell"),
                ),
                Some(libc::EBUSY) => {
                    io::Error::new(io::ErrorKind::ResourceBusy, format!("another program uses `{name}`"))
                }
                _ => error,
            });
        }
        Ok(Card(file))
    }
    // ANCHOR_END: open

    /// One frame. `WouldBlock` if there's none.
    pub fn receive(&self, space: &mut [u8]) -> io::Result<usize> {
        (&self.0).read(space)
    }

    pub fn send(&self, frame: &[u8]) -> io::Result<()> {
        (&self.0).write(frame).map(drop)
    }
}

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
