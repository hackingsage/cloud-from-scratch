//! The host on the runtime: one task owns the card, and sockets like those in `runtime::net`.

use crate::card::Card;
use crate::connection::{Error, State};
use crate::host::{CantConnect, Config, Event, Host, Id};
use crate::wire::Mac;
use runtime::net::Async;
use runtime::{Sleep, sleep_until, spawn};
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

/// shortcut: one lock for all connections. Give each its own if many threads fight for it
struct Shared(Mutex<Inner>);

struct Inner {
    host: Host,
    waiting: HashMap<Id, Waiting>,
    accepting: HashMap<u16, Vec<Waker>>,
    /// The task that owns the card, and whether somebody has something for it
    task: Option<Waker>,
    rung: bool,
    /// How many `Stack`s, listeners and streams there are
    users: usize,
    /// The card is gone.
    broken: Option<io::ErrorKind>,
}

#[derive(Default)]
struct Waiting {
    read: Vec<Waker>,
    write: Vec<Waker>,
}

fn wait(line: &mut Vec<Waker>, cx: &Context) {
    if !line.iter().any(|w| w.will_wake(cx.waker())) {
        line.push(cx.waker().clone());
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // ANCHOR: act
    /// Does something under the lock. If there's something to send afterwards, the task that owns the card gets to know.
    fn act<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let mut inner = self.lock();
        let result = f(&mut inner);
        let mut task = None;
        if inner.host.wants_to_send() || inner.users == 0 {
            inner.rung = true;
            task = inner.task.take();
        }
        drop(inner);
        if let Some(task) = task {
            task.wake(); // never under the lock
        }
        result
    }
    // ANCHOR_END: act
}

impl Inner {
    /// Who has to be woken because of the news?
    fn wakers(&mut self) -> Vec<Waker> {
        let mut wakers = Vec::new();
        for event in self.host.news() {
            match event {
                Event::Connection(id) => {
                    if let Some(w) = self.waiting.get_mut(&id) {
                        wakers.append(&mut w.read);
                        wakers.append(&mut w.write);
                    }
                }
                Event::Listener(port) => wakers.extend(self.accepting.remove(&port).unwrap_or_default()),
            }
        }
        wakers
    }

    fn check(&self) -> io::Result<()> {
        self.broken.map_or(Ok(()), |kind| Err(io::Error::new(kind, "the network card is gone")))
    }
}

// ---- The task that owns the card ----

struct Driver {
    card: Async<Card>,
    shared: Arc<Shared>,
    unsent: VecDeque<Vec<u8>>,
    space: Vec<u8>,
    sleep: Sleep,
}

/// So many frames, and then it's somebody else's turn.
const FRAMES: usize = 64;

impl Driver {
    // ANCHOR: driver
    /// One round. `true` if there may be more to do right away.
    fn round(&mut self, cx: &mut Context) -> io::Result<bool> {
        // What has arrived
        let mut arrived = Vec::new();
        while arrived.len() < FRAMES
            && let Poll::Ready(count) = self.card.poll_read_with(cx, |c| c.receive(&mut self.space))
        {
            arrived.push(self.space[..count?].to_vec());
        }
        let now = Instant::now();
        let wakers = {
            let mut inner = self.shared.lock();
            for frame in &arrived {
                inner.host.frame_in(now, frame);
            }
            // What has to go out
            while self.unsent.len() < FRAMES
                && let Some(frame) = inner.host.frame_out(now)
            {
                self.unsent.push_back(frame);
            }
            inner.wakers()
        };
        wakers.into_iter().for_each(Waker::wake);
        let full = self.unsent.len() >= FRAMES;
        while let Some(frame) = self.unsent.front() {
            // If the card doesn't want it, it's lost, like on a cable. TCP can live with that.
            if self.card.poll_write_with(cx, |c| c.send(frame)).is_pending() {
                return Ok(false);
            }
            self.unsent.pop_front();
        }
        Ok(full || arrived.len() >= FRAMES)
    }
    // ANCHOR_END: driver
}

impl Future for Driver {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<()> {
        let this = &mut *self;
        loop {
            match this.round(cx) {
                Ok(true) => {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                Ok(false) => {}
                Err(e) => {
                    let wakers = {
                        let mut inner = this.shared.lock();
                        inner.broken = Some(e.kind());
                        let mut wakers: Vec<Waker> = inner.accepting.drain().flat_map(|(_, w)| w).collect();
                        wakers.extend(
                            inner.waiting.drain().flat_map(|(_, w)| w.read.into_iter().chain(w.write)),
                        );
                        wakers
                    };
                    wakers.into_iter().for_each(Waker::wake);
                    return Poll::Ready(());
                }
            }
            // First announce, then look again.
            let time = {
                let mut inner = this.shared.lock();
                inner.task = Some(cx.waker().clone());
                if std::mem::take(&mut inner.rung) {
                    continue;
                }
                if inner.users == 0 && inner.host.connections() == 0 {
                    return Poll::Ready(());
                }
                inner.host.next_time()
            };
            match time {
                Some(time) => {
                    this.sleep.reset(time);
                    if Pin::new(&mut this.sleep).poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                }
                None => return Poll::Pending,
            }
        }
    }
}

// ---- For users ----

/// One machine in the network of a virtual card.
pub struct Stack {
    shared: Arc<Shared>,
    address: Ipv4Addr,
}

impl Stack {
    /// Takes over a virtual card, as `address`, for example `10.7.0.2/24`. Must be called inside of a runtime.
    pub fn open(card: &str, address: &str) -> io::Result<Stack> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "an address looks like 10.7.0.2/24");
        let (ip, prefix) = address.split_once('/').ok_or_else(invalid)?;
        let ip: Ipv4Addr = ip.parse().map_err(|_| invalid())?;
        let prefix = prefix.parse().ok().filter(|p| (1..=30).contains(p)).ok_or_else(invalid)?;
        let card = Async::new(Card::open(card)?)?;
        // `std` begins each of its hash maps with new random numbers. We need nothing better.
        let key = [1, 2].map(|n| RandomState::new().hash_one(n));
        let shared = Arc::new(Shared(Mutex::new(Inner {
            host: Host::new(Config { mac: Mac::OURS, address: ip, prefix, key }),
            waiting: HashMap::new(),
            accepting: HashMap::new(),
            task: None,
            rung: false,
            users: 1,
            broken: None,
        })));
        let sleep = sleep_until(Instant::now());
        spawn(Driver { card, shared: shared.clone(), unsent: VecDeque::new(), space: vec![0; 2048], sleep });
        Ok(Stack { shared, address: ip })
    }

    pub fn listen(&self, port: u16) -> io::Result<TcpListener> {
        let mut inner = self.shared.lock();
        inner.check()?;
        if !inner.host.listen(port) {
            return Err(io::ErrorKind::AddrInUse.into());
        }
        inner.users += 1;
        Ok(TcpListener { shared: self.shared.clone(), local: SocketAddrV4::new(self.address, port) })
    }

    pub async fn connect(&self, to: SocketAddrV4) -> io::Result<TcpStream> {
        let id = self.shared.act(|inner| {
            inner.check()?;
            let id = inner.host.connect(Instant::now(), to).map_err(|e| match e {
                CantConnect::Unreachable => io::ErrorKind::HostUnreachable,
                CantConnect::Full => io::ErrorKind::AddrNotAvailable,
            })?;
            inner.users += 1;
            inner.waiting.insert(id, Waiting::default());
            io::Result::Ok(id)
        })?;
        let stream = TcpStream { shared: self.shared.clone(), id }; // if we're dropped while we wait, this cleans up
        std::future::poll_fn(|cx| {
            stream.poll(
                cx,
                |w| &mut w.write,
                |c| match (c.error(), c.state()) {
                    (Some(error), _) => Some(Err(error)),
                    (None, State::SynSent | State::SynReceived) => None,
                    _ => Some(Ok(())),
                },
            )
        })
        .await?;
        Ok(stream)
    }

    /// Waits until all connections are closed and everything has arrived, but not longer than this. All streams and
    /// listeners must have been dropped.
    pub async fn finish(self, longest: Duration) {
        let end = Instant::now() + longest;
        // shortcut: looks every 5 milliseconds. It happens once, at the end of a program
        while Instant::now() < end && self.shared.lock().host.busy() {
            runtime::sleep(Duration::from_millis(5)).await;
        }
    }
}

impl Clone for Stack {
    fn clone(&self) -> Stack {
        self.shared.lock().users += 1;
        Stack { shared: self.shared.clone(), address: self.address }
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        self.shared.act(|inner| inner.users -= 1);
    }
}

/// Waits for connections.
pub struct TcpListener {
    shared: Arc<Shared>,
    local: SocketAddrV4,
}

impl TcpListener {
    /// The next connection, and where it comes from. If this future is dropped, no connection is lost.
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddrV4)> {
        let port = self.local.port();
        std::future::poll_fn(|cx| {
            let mut inner = self.shared.lock();
            inner.check()?;
            let Some(id) = inner.host.accept(port) else {
                wait(inner.accepting.entry(port).or_default(), cx);
                return Poll::Pending;
            };
            let remote = inner.host.with(id, |c| c.ends().remote).expect("it was just accepted");
            inner.users += 1;
            inner.waiting.insert(id, Waiting::default());
            Poll::Ready(Ok((TcpStream { shared: self.shared.clone(), id }, remote)))
        })
        .await
    }

    pub fn local_addr(&self) -> SocketAddrV4 {
        self.local
    }
}

impl Drop for TcpListener {
    fn drop(&mut self) {
        self.shared.act(|inner| {
            inner.host.stop_listening(self.local.port());
            inner.users -= 1;
        });
    }
}

/// A connection. If it's dropped, everything that was written still arrives. But not if they've sent something that nobody
/// has read, or still send something: then it's broken off, as in Linux.
pub struct TcpStream {
    shared: Arc<Shared>,
    id: Id,
}

impl TcpStream {
    /// Asks the connection, and waits if it has no answer yet.
    fn poll<R>(
        &self,
        cx: &mut Context,
        line: impl FnOnce(&mut Waiting) -> &mut Vec<Waker>,
        ask: impl FnOnce(&mut crate::connection::Connection) -> Option<Result<R, Error>>,
    ) -> Poll<io::Result<R>> {
        self.shared.act(|inner| {
            inner.check()?;
            let answer = inner.host.with(self.id, ask).unwrap_or(Some(Err(Error::Closed)));
            match answer {
                Some(answer) => Poll::Ready(answer.map_err(|e| to_io(e).into())),
                None => {
                    wait(line(inner.waiting.entry(self.id).or_default()), cx);
                    Poll::Pending
                }
            }
        })
    }

    pub fn poll_read(&self, cx: &mut Context, space: &mut [u8]) -> Poll<io::Result<usize>> {
        self.poll(cx, |w| &mut w.read, |c| c.read(space).transpose())
    }

    pub fn poll_write(&self, cx: &mut Context, data: &[u8]) -> Poll<io::Result<usize>> {
        self.poll(
            cx,
            |w| &mut w.write,
            |c| match c.write(data) {
                Ok(0) if !data.is_empty() => None,
                result => Some(result),
            },
        )
    }

    /// Waits until something arrives, and says how many bytes. 0 is the end. If this future is dropped, nothing is lost.
    ///
    /// If the other side disappears without a word, this waits forever: there's no keep-alive. Use `runtime::timeout`.
    pub async fn read(&self, space: &mut [u8]) -> io::Result<usize> {
        std::future::poll_fn(|cx| self.poll_read(cx, space)).await
    }

    /// Writes as much as there's space for, at least one byte.
    pub async fn write(&self, data: &[u8]) -> io::Result<usize> {
        std::future::poll_fn(|cx| self.poll_write(cx, data)).await
    }

    /// If this future is dropped, a part may have been written already.
    pub async fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            data = &data[self.write(data).await?..];
        }
        Ok(())
    }

    /// Says goodbye after everything that was written, unless it's only about reading. That does nothing here.
    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        if how == Shutdown::Read {
            return Ok(());
        }
        let writing = self.shared.act(|inner| {
            inner.host.with(self.id, |c| c.close());
            inner.waiting.get_mut(&self.id).map(|w| std::mem::take(&mut w.write))
        });
        writing.into_iter().flatten().for_each(Waker::wake); // they get an error now
        Ok(())
    }

    /// Small writes leave at once, and don't wait for the confirmation of the last one.
    pub fn set_nodelay(&self, on: bool) -> io::Result<()> {
        self.shared.act(|inner| inner.host.with(self.id, |c| c.set_nodelay(on)));
        Ok(())
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddrV4> {
        self.ends().map(|e| e.remote)
    }

    pub fn local_addr(&self) -> io::Result<SocketAddrV4> {
        self.ends().map(|e| e.local)
    }

    fn ends(&self) -> io::Result<crate::connection::Ends> {
        self.shared.lock().host.with(self.id, |c| c.ends()).ok_or(io::ErrorKind::NotConnected.into())
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        let waiting = self.shared.act(|inner| {
            inner.host.forget(self.id);
            inner.users -= 1;
            inner.waiting.remove(&self.id)
        });
        drop(waiting); // not under the lock
    }
}

fn to_io(error: Error) -> io::ErrorKind {
    match error {
        Error::Refused => io::ErrorKind::ConnectionRefused,
        Error::Reset => io::ErrorKind::ConnectionReset,
        Error::TimedOut => io::ErrorKind::TimedOut,
        Error::Closed => io::ErrorKind::BrokenPipe,
    }
}
