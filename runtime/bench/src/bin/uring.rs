//! One thread with `io_uring`. We don't ask "is it ready?" and then read. We say "read this, and tell me when it's done",
//! for many connections with a single system call.
use std::os::fd::{AsRawFd, IntoRawFd};
use std::sync::atomic::{AtomicU32, Ordering::*};

// From linux/io_uring.h
#[repr(C)]
#[derive(Default)]
struct Params {
    sq_entries: u32,
    cq_entries: u32,
    flags: u32,
    unused: [u32; 7],
    sq: Offsets,
    cq: Offsets,
}

#[repr(C)]
#[derive(Default)]
struct Offsets {
    head: u32,
    tail: u32,
    mask: u32,
    entries: u32,
    flags_or_overflow: u32,
    dropped_or_cqes: u32,
    array_or_flags: u32,
    unused: [u32; 3],
}

/// A wish.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Submission {
    what: u8,
    flags: u8,
    priority: u16,
    fd: i32,
    offset: u64,
    address: u64,
    length: u32,
    more: u32,
    token: u64,
    unused: [u64; 3],
}

/// And its result.
#[repr(C)]
#[derive(Clone, Copy)]
struct Completion {
    token: u64,
    result: i32,
    flags: u32,
}

const ACCEPT: u8 = 13;
const SEND: u8 = 26;
const RECV: u8 = 27;
const WISHES: u32 = 4096;
const RESULTS: u32 = 65536;

struct Ring {
    fd: i32,
    tail: *const AtomicU32,
    wishes: *mut Submission,
    head: *const AtomicU32,
    results_tail: *const AtomicU32,
    results: *const Completion,
    waiting: u32,
}

fn check(result: i64) -> i64 {
    assert!(result >= 0, "{}", std::io::Error::last_os_error());
    result
}

impl Ring {
    fn new() -> Ring {
        // Results in a queue of its own size, only one thread, and work in the kernel only while we wait there
        let flags = 1 << 3 | 1 << 12 | 1 << 13;
        let mut p = Params { flags, cq_entries: RESULTS, ..Params::default() };
        let fd = check(unsafe { libc::syscall(libc::SYS_io_uring_setup, WISHES, &mut p) }) as i32;
        let map = |size: usize, offset: i64| {
            let (access, kind) = (libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED | libc::MAP_POPULATE);
            let at = unsafe { libc::mmap(std::ptr::null_mut(), size, access, kind, fd, offset) };
            assert_ne!(at, libc::MAP_FAILED);
            at.cast::<u8>()
        };
        assert_eq!((size_of::<Params>(), size_of::<Submission>(), size_of::<Completion>()), (120, 64, 16));
        assert_eq!((p.sq_entries, p.cq_entries), (WISHES, RESULTS));
        // SAFETY: Linux tells us these offsets, and maps at least as much as they need.
        unsafe {
            let sq = map(p.sq.array_or_flags as usize + 4 * WISHES as usize, 0);
            let cq = map(p.cq.dropped_or_cqes as usize + 16 * RESULTS as usize, 0x800_0000);
            let wishes = map(64 * WISHES as usize, 0x1000_0000);
            // Wish number i is always at place i.
            let array = sq.add(p.sq.array_or_flags as usize).cast::<u32>();
            (0..WISHES).for_each(|i| array.add(i as usize).write(i));
            Ring {
                fd,
                tail: sq.add(p.sq.tail as usize).cast(),
                wishes: wishes.cast(),
                head: cq.add(p.cq.head as usize).cast(),
                results_tail: cq.add(p.cq.tail as usize).cast(),
                results: cq.add(p.cq.dropped_or_cqes as usize).cast(),
                waiting: 0,
            }
        }
    }

    fn enter(&mut self, wait_for: u32) {
        loop {
            let done = unsafe {
                libc::syscall(
                    libc::SYS_io_uring_enter,
                    self.fd,
                    self.waiting,
                    wait_for,
                    1,
                    std::ptr::null::<u8>(),
                    0,
                )
            };
            if done >= 0 {
                self.waiting -= done as u32;
                return;
            }
            let error = std::io::Error::last_os_error();
            assert_eq!(error.kind(), std::io::ErrorKind::Interrupted, "{error}");
        }
    }

    fn wish(&mut self, wish: Submission) {
        while self.waiting == WISHES {
            self.enter(0);
        }
        // SAFETY: only we write here, and Linux doesn't look behind the tail.
        unsafe {
            let tail = (*self.tail).load(Relaxed);
            self.wishes.add((tail % WISHES) as usize).write(wish);
            (*self.tail).store(tail.wrapping_add(1), Release);
        }
        self.waiting += 1;
    }

    /// Hands in all wishes, and waits for at least one result. All of that is one system call.
    fn wait(&mut self, mut each: impl FnMut(&mut Ring, Completion)) {
        self.enter(1);
        unsafe {
            let mut head = (*self.head).load(Relaxed);
            while head != (*self.results_tail).load(Acquire) {
                let result = self.results.add((head % RESULTS) as usize).read();
                head = head.wrapping_add(1);
                (*self.head).store(head, Release);
                each(self, result);
            }
        }
    }
}

struct Connection {
    fd: i32,
    buffer: Box<[u8; 4096]>, // stays where it is while Linux writes into it
    from: usize,
    to: usize,
}

impl Connection {
    fn wish(&mut self, number: u64, what: u8) -> Submission {
        let part = if what == RECV { &mut self.buffer[..] } else { &mut self.buffer[self.from..self.to] };
        let (address, length) = (part.as_mut_ptr() as u64, part.len() as u32);
        let more = if what == SEND { libc::MSG_NOSIGNAL as u32 } else { 0 };
        Submission {
            what,
            fd: self.fd,
            address,
            length,
            more,
            token: number << 8 | what as u64,
            ..Default::default()
        }
    }
}

fn main() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    println!("{}", listener.local_addr().unwrap().port());
    let mut ring = Ring::new();
    let accept =
        Submission { what: ACCEPT, fd: listener.as_raw_fd(), token: ACCEPT as u64, ..Default::default() };
    ring.wish(accept);
    let mut connections: Vec<Connection> = Vec::new(); // shortcut: closed ones keep their place, it's only for measuring
    loop {
        ring.wait(|ring, done| {
            let (number, what) = (done.token >> 8, done.token as u8);
            if what == ACCEPT {
                ring.wish(accept);
                let number = connections.len() as u64;
                assert!(done.result >= 0, "accept: {}", std::io::Error::from_raw_os_error(-done.result));
                let stream: std::net::TcpStream = unsafe { std::os::fd::FromRawFd::from_raw_fd(done.result) };
                stream.set_nodelay(true).unwrap();
                let fd = stream.into_raw_fd();
                connections.push(Connection { fd, buffer: Box::new([0; 4096]), from: 0, to: 0 });
                return ring.wish(connections[number as usize].wish(number, RECV));
            }
            let c = &mut connections[number as usize];
            if done.result <= 0 {
                unsafe { libc::close(c.fd) };
            } else if what == RECV {
                (c.from, c.to) = (0, done.result as usize);
                ring.wish(c.wish(number, SEND));
            } else {
                c.from += done.result as usize;
                ring.wish(c.wish(number, if c.from < c.to { SEND } else { RECV }));
            }
        });
    }
}
