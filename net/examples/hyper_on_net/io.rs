//! What `hyper` wants to know: how to read and how to write.

use hyper::rt::{Read, ReadBufCursor, Write};
use net::TcpStream;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

// ANCHOR: io
pub struct Io(pub TcpStream);

impl Read for Io {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context, mut buffer: ReadBufCursor) -> Poll<io::Result<()>> {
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
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(self.0.shutdown(std::net::Shutdown::Write))
    }
}
// ANCHOR_END: io
