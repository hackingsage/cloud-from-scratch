//! The first attempt: one thread, one queue, and `epoll`. It works, and the book shows where it isn't enough.

use crate::sys::{Doorbell, Epoll, Happened, NOTHING};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::pin::{Pin, pin};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

// ANCHOR: waker
/// What a waker needs to know, wherever it's called: which task, and where it has to go.
struct Bell {
    task: u64,
    shared: Arc<Shared>,
}

struct Shared {
    ready: Mutex<VecDeque<u64>>,
    doorbell: Doorbell,
    thread: ThreadId,
}

impl Wake for Bell {
    fn wake(self: Arc<Self>) {
        self.shared.ready.lock().unwrap().push_back(self.task);
        if std::thread::current().id() != self.shared.thread {
            self.shared.doorbell.ring(); // the runtime may be asleep
        }
    }
}
// ANCHOR_END: waker

type Task = Pin<Box<dyn Future<Output = ()>>>;

struct Runtime {
    shared: Arc<Shared>,
    tasks: RefCell<HashMap<u64, Task>>,
    next: Cell<u64>,
    epoll: Epoll,
    /// Who waits for which file. shortcut: one waiter for each file, `net.rs` has one for each direction
    files: RefCell<HashMap<u64, Waker>>,
    timers: RefCell<BTreeMap<(Instant, u64), Waker>>,
}

thread_local! {
    static HERE: RefCell<Option<Rc<Runtime>>> = const { RefCell::new(None) };
}

fn here() -> Rc<Runtime> {
    HERE.with_borrow(|r| r.clone()).expect("there is no runtime on this thread. Call this inside of block_on")
}

const MAIN: u64 = 0;
const DOORBELL: u64 = u64::MAX;

impl Runtime {
    fn new() -> io::Result<Runtime> {
        let epoll = Epoll::new()?;
        let doorbell = Doorbell::new(&epoll, DOORBELL)?;
        let thread = std::thread::current().id();
        Ok(Runtime {
            shared: Arc::new(Shared { ready: Mutex::new([MAIN].into()), doorbell, thread }),
            tasks: RefCell::default(),
            next: Cell::new(MAIN + 1),
            epoll,
            files: RefCell::default(),
            timers: RefCell::default(),
        })
    }

    fn number(&self) -> u64 {
        self.next.replace(self.next.get() + 1)
    }

    fn waker(&self, task: u64) -> Waker {
        Arc::new(Bell { task, shared: self.shared.clone() }).into()
    }

    // ANCHOR: run
    fn run<F: Future>(&self, mut main: Pin<&mut F>) -> F::Output {
        loop {
            let ready = std::mem::take(&mut *self.shared.ready.lock().unwrap());
            for id in ready {
                let waker = self.waker(id);
                let mut cx = Context::from_waker(&waker);
                if id == MAIN {
                    if let Poll::Ready(result) = main.as_mut().poll(&mut cx) {
                        return result;
                    }
                    continue;
                }
                // While it runs, it isn't in the table: it may want to spawn others.
                let Some(mut task) = self.tasks.borrow_mut().remove(&id) else { continue };
                if task.as_mut().poll(&mut cx).is_pending() {
                    self.tasks.borrow_mut().insert(id, task);
                }
            }
            self.wait();
        }
    }
    // ANCHOR_END: run

    // ANCHOR: wait
    /// Sleeps until a file or a timer is ready. Looks only briefly if there are tasks that could run.
    fn wait(&self) {
        let next =
            self.timers.borrow().keys().next().map(|(at, _)| at.saturating_duration_since(Instant::now()));
        let longest = if self.shared.ready.lock().unwrap().is_empty() { next } else { Some(Duration::ZERO) };
        let mut space: [Happened; 64] = [NOTHING; 64];
        for event in self.epoll.wait(&mut space, longest).expect("epoll_wait") {
            if event.u64 == DOORBELL {
                self.shared.doorbell.answer();
            } else if let Some(waker) = self.files.borrow_mut().remove(&{ event.u64 }) {
                waker.wake();
            }
        }
        let later = self.timers.borrow_mut().split_off(&(Instant::now(), u64::MAX));
        self.timers.replace(later).into_values().for_each(Waker::wake);
    }
    // ANCHOR_END: wait

    /// Wakes this task when the file is ready, once.
    fn watch(&self, file: BorrowedFd, events: libc::c_int, waker: &Waker) -> io::Result<()> {
        let token = file.as_raw_fd() as u64;
        self.files.borrow_mut().insert(token, waker.clone());
        match self.epoll.change(file, events | libc::EPOLLONESHOT, token) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.epoll.add(file, events | libc::EPOLLONESHOT, token)
            }
            result => result,
        }
    }
}

// ANCHOR: block_on
/// Runs this future to its end on the current thread, and all that it spawns meanwhile.
pub fn block_on<F: Future>(future: F) -> F::Output {
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            // Dropping a task may need the runtime again, so it stays until they're gone.
            while let Some(task) = { here().tasks.borrow_mut().extract_if(|_, _| true).next() } {
                drop(task);
            }
            HERE.set(None);
        }
    }
    assert!(HERE.with_borrow(|r| r.is_none()), "block_on inside of block_on");
    let runtime = Rc::new(Runtime::new().expect("epoll"));
    HERE.set(Some(runtime.clone()));
    let _leave = Leave;
    runtime.run(pin!(future))
}
// ANCHOR_END: block_on

pub fn spawn(future: impl Future<Output = ()> + 'static) {
    let runtime = here();
    let id = runtime.number();
    runtime.tasks.borrow_mut().insert(id, Box::pin(future));
    runtime.shared.ready.lock().unwrap().push_back(id);
}

pub async fn sleep(time: Duration) {
    let runtime = here();
    let timer = (Instant::now() + time, runtime.number());
    std::future::poll_fn(|cx| {
        if Instant::now() >= timer.0 {
            return Poll::Ready(());
        }
        runtime.timers.borrow_mut().insert(timer, cx.waker().clone());
        Poll::Pending
    })
    .await
}

// ANCHOR: until
/// Tries, and as long as the answer is "it would block", waits until the file is ready and tries again.
async fn until<R>(
    file: impl AsFd,
    events: libc::c_int,
    mut try_it: impl FnMut() -> io::Result<R>,
) -> io::Result<R> {
    std::future::poll_fn(|cx| {
        loop {
            match try_it() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    here().watch(file.as_fd(), events, cx.waker())?;
                    return Poll::Pending;
                }
                result => return Poll::Ready(result),
            }
        }
    })
    .await
}
// ANCHOR_END: until

pub struct Listener(TcpListener);
pub struct Stream(TcpStream);

impl Listener {
    pub fn bind(address: impl ToSocketAddrs) -> io::Result<Listener> {
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        Ok(Listener(listener))
    }

    pub fn address(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }

    pub async fn accept(&self) -> io::Result<Stream> {
        let (stream, _) = until(&self.0, libc::EPOLLIN, || self.0.accept()).await?;
        stream.set_nonblocking(true)?;
        Ok(Stream(stream))
    }
}

impl Stream {
    /// How many bytes have arrived. 0 is the end.
    pub async fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        until(&self.0, libc::EPOLLIN, || (&self.0).read(buffer)).await
    }

    pub async fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            match until(&self.0, libc::EPOLLOUT, || (&self.0).write(data)).await? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => data = &data[n..],
            }
        }
        Ok(())
    }
}
