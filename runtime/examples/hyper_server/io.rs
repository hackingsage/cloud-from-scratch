//! What `hyper` wants to know about a runtime: how to read, how to write, and how to sleep.

use hyper::rt::{Read, ReadBufCursor, Sleep, Timer, Write};
use runtime::net::TcpStream;
use std::io::{self, IoSlice, Write as _};
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

// ANCHOR: io
pub struct Io(pub TcpStream);

impl Read for Io {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context, mut buffer: ReadBufCursor) -> Poll<io::Result<()>> {
        // `hyper` keeps count of what's filled. It finds out about the end because nothing was added.
        let n = ready!(self.0.poll_read(cx, buffer.initialize_unfilled()))?;
        // SAFETY: `poll_read` has written that many bytes at the beginning of the space.
        unsafe { buffer.advance(n) };
        Poll::Ready(Ok(()))
    }
}

impl Write for Io {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context, data: &[u8]) -> Poll<io::Result<usize>> {
        self.0.poll_write(cx, data)
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(())) // we keep nothing back
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(self.0.shutdown(std::net::Shutdown::Write))
    }

    fn is_write_vectored(&self) -> bool {
        true
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context,
        parts: &[IoSlice],
    ) -> Poll<io::Result<usize>> {
        self.0.poll_write_with(cx, |mut socket| socket.write_vectored(parts))
    }
}

#[derive(Clone)]
pub struct Clock;

struct Alarm(runtime::Sleep);

impl Future for Alarm {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<()> {
        Pin::new(&mut self.0).poll(cx)
    }
}

impl Sleep for Alarm {}

impl Timer for Clock {
    fn sleep(&self, time: Duration) -> Pin<Box<dyn Sleep>> {
        Box::pin(Alarm(runtime::sleep(time)))
    }

    fn sleep_until(&self, at: Instant) -> Pin<Box<dyn Sleep>> {
        Box::pin(Alarm(runtime::sleep_until(at)))
    }
}
// ANCHOR_END: io
