//! Sockets, and everything else that Linux can tell news about.

use crate::reactor::{File, READ, WRITE};
use crate::scheduler::{Shared, current};
use crate::sys;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, ToSocketAddrs};
use std::os::fd::AsFd;
use std::sync::Arc;
use std::task::{Context, Poll};

/// Something that can wait without a thread of its own: a socket, a pipe, or a virtual network card.
///
/// The functions with `poll` in their name are for those who write futures by hand. They remember only the last task that
/// has asked for each direction. With the others, any number of tasks may wait at once.
pub struct Async<T: AsFd> {
    file: Arc<File>,
    shared: Arc<Shared>,
    io: T,
}

/// The name of whoever uses the functions with `poll`.
const LAST: u64 = 0;

impl<T: AsFd> Async<T> {
    /// Must be called inside of a runtime. Normal files give an error: for them, Linux has no news.
    pub fn new(io: T) -> io::Result<Async<T>> {
        let shared = current();
        sys::never_block(io.as_fd())?;
        let file = shared.reactor.add(io.as_fd())?;
        Ok(Async { file, shared, io })
    }

    pub fn get_ref(&self) -> &T {
        &self.io
    }

    /// Calls `try_it` until it doesn't say `WouldBlock` any more, and sleeps in between. If this future is dropped while it
    /// waits, nothing has happened.
    pub async fn read_with<R>(&self, try_it: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.wait(READ, try_it, |_| false).await
    }

    pub async fn write_with<R>(&self, try_it: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        self.wait(WRITE, try_it, |_| false).await
    }

    pub fn poll_read_with<R>(
        &self,
        cx: &mut Context,
        mut try_it: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.shared.reactor.poll_file(&self.file, READ, LAST, cx, || try_it(&self.io), |_| false)
    }

    pub fn poll_write_with<R>(
        &self,
        cx: &mut Context,
        mut try_it: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.shared.reactor.poll_file(&self.file, WRITE, LAST, cx, || try_it(&self.io), |_| false)
    }

    // ANCHOR: wait
    async fn wait<R>(
        &self,
        direction: usize,
        mut try_it: impl FnMut(&T) -> io::Result<R>,
        was_all: impl Fn(&R) -> bool,
    ) -> io::Result<R> {
        /// Takes our entry out again when we're dropped, or done.
        struct Waiting<'a>(&'a File, usize, Option<u64>);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                if let Some(name) = self.2 {
                    self.0.forget(self.1, name);
                }
            }
        }
        let reactor = &self.shared.reactor;
        let mut waiting = Waiting(&self.file, direction, None);
        std::future::poll_fn(|cx| {
            let name = waiting.2.unwrap_or_else(|| reactor.number());
            let result = reactor.poll_file(&self.file, direction, name, cx, || try_it(&self.io), &was_all);
            if result.is_pending() {
                waiting.2 = Some(name);
            }
            result
        })
        .await
    }
    // ANCHOR_END: wait
}

impl<T: AsFd> Drop for Async<T> {
    fn drop(&mut self) {
        self.shared.reactor.remove(&self.file, self.io.as_fd());
    }
}

// ANCHOR: was_all
/// Less than what was possible: then there's nothing more, for now. But Linux never moves more than 2 GiB with one call,
/// so with such amounts, it doesn't mean anything.
///
/// shortcut: "urgent" bytes of TCP (`MSG_OOB`) stop a read as well, and what's behind them waits for the next news. Tokio
/// does the same. If somebody really uses them, always try again
pub(crate) fn was_all(moved: usize, possible: usize) -> bool {
    0 < moved && moved < possible && moved < 1 << 30
}
// ANCHOR_END: was_all

/// Waits for connections.
pub struct TcpListener(Async<std::net::TcpListener>);

impl TcpListener {
    /// With a name instead of an address, it's looked up here, and that may block. It's meant for the start of a program.
    pub fn bind(address: impl ToSocketAddrs) -> io::Result<TcpListener> {
        Async::new(std::net::TcpListener::bind(address)?).map(TcpListener)
    }

    /// The next connection, and where it comes from. If this future is dropped, no connection is lost.
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        let (stream, from) = self.0.read_with(|l| l.accept()).await?;
        Ok((TcpStream(Async::new(stream)?), from))
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.io.local_addr()
    }
}

/// A connection. Reading and writing need only `&self`, so two tasks can share it in an `Arc`.
pub struct TcpStream(Async<std::net::TcpStream>);

impl TcpStream {
    /// Connects to a name such as `example.com:80`. It's looked up on another thread, and then each address is tried.
    pub async fn connect_to(name: impl ToSocketAddrs + Send + 'static) -> io::Result<TcpStream> {
        let look_up = move || name.to_socket_addrs().map(|all| all.collect::<Vec<_>>());
        let addresses = crate::unblock(look_up).await.map_err(|e| io::Error::other(e.to_string()))??;
        let mut result = Err(io::Error::new(io::ErrorKind::NotFound, "this name has no address"));
        for address in addresses {
            result = TcpStream::connect(address).await;
            if result.is_ok() {
                break;
            }
        }
        result
    }

    // ANCHOR: connect
    pub async fn connect(to: SocketAddr) -> io::Result<TcpStream> {
        let stream = Async::new(sys::begin_connect(to)?)?;
        // When it's writable, it's connected or has failed. Before that, it has no other side yet.
        let connected = |stream: &std::net::TcpStream| match stream.take_error()? {
            Some(error) => Err(error),
            None => match stream.peer_addr() {
                Err(e) if e.kind() == io::ErrorKind::NotConnected => Err(io::ErrorKind::WouldBlock.into()),
                other => other,
            },
        };
        stream.write_with(connected).await?;
        Ok(TcpStream(stream))
    }
    // ANCHOR_END: connect

    /// Waits until something arrives, and says how many bytes. 0 is the end. If this future is dropped, nothing is lost.
    pub async fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let space = buffer.len();
        self.0.wait(READ, |mut s| s.read(buffer), |&n| was_all(n, space)).await
    }

    /// Writes as much as there's space for, at least one byte.
    pub async fn write(&self, data: &[u8]) -> io::Result<usize> {
        self.0.wait(WRITE, |mut s| s.write(data), |&n| was_all(n, data.len())).await
    }

    /// If this future is dropped, a part may have been written already.
    pub async fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            match self.write(data).await? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => data = &data[n..],
            }
        }
        Ok(())
    }

    pub fn poll_read(&self, cx: &mut Context, buffer: &mut [u8]) -> Poll<io::Result<usize>> {
        let (a, space) = (&self.0, buffer.len());
        let read = || (&a.io).read(buffer);
        a.shared.reactor.poll_file(&a.file, READ, LAST, cx, read, |&n| was_all(n, space))
    }

    pub fn poll_write(&self, cx: &mut Context, data: &[u8]) -> Poll<io::Result<usize>> {
        let a = &self.0;
        a.shared.reactor.poll_file(
            &a.file,
            WRITE,
            LAST,
            cx,
            || (&a.io).write(data),
            |&n| was_all(n, data.len()),
        )
    }

    /// For other ways to write, such as several pieces at once.
    pub fn poll_write_with<R>(
        &self,
        cx: &mut Context,
        try_it: impl FnMut(&std::net::TcpStream) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.0.poll_write_with(cx, try_it)
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.0.io.shutdown(how)
    }

    pub fn set_nodelay(&self, on: bool) -> io::Result<()> {
        self.0.io.set_nodelay(on)
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.0.io.peer_addr()
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.io.local_addr()
    }
}
