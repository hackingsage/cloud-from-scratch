//! Control over another process. This is the only file that calls ptrace.
//!
//! Linux tells us about every stop of every thread, one at a time, through `waitpid`. `handle` deals with the ones that
//! are only our business, such as a new thread, and turns the others into an `Event`.

use crate::error::{Error, Result};
use crate::fail;
use nix::errno::Errno;
use nix::libc::{self, c_int, c_long, c_void, pid_t};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst};

pub type Tid = pid_t;
pub type Regs = libc::user_regs_struct;

const EVENT_STOP: c_int = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The thread ran into one of our `int3`. Its `rip` is already back at this address.
    Breakpoint(u64),
    /// The single step that we asked for is done.
    Step,
    /// The processor saw writes to what these debug registers watch.
    Watch(Vec<usize>),
    /// The program is about to get this signal. It does get it when it goes on.
    Signal {
        number: c_int,
        addr: Option<u64>,
    },
    /// The process is a different program now.
    Exec,
    Interrupted,
    ThreadExited,
    Exited(i32),
    Killed(c_int),
}

pub struct Thread {
    /// 1, 2, 3, ... in the order in which we met them.
    pub number: usize,
    running: bool,
    /// Signals that it still has to get, with everything that Linux said about them.
    signals: VecDeque<(c_int, Option<libc::siginfo_t>)>,
    /// It stands still because of a signal. Only then can it be given another one.
    at_signal: bool,
    /// The breakpoint at this address was already reported for this thread, so it's stepped over and not hit again.
    pub reported: Option<u64>,
}

/// What a thread should do after a stop that's only our business.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Still,
    All,
    Step(Tid),
}

pub struct Process {
    pub pid: Tid,
    /// We started it, so it ends with us.
    pub started: bool,
    pub threads: BTreeMap<Tid, Thread>,
    pub ended: bool,
    mode: Mode,
    /// Events that arrived while we were busy with another one.
    queue: VecDeque<(Tid, Event)>,
    /// New threads and children whose first stop came before we heard of their birth.
    early: HashSet<Tid>,
    next_number: usize,
    mem: File,
    /// Address, original byte, and how many want it. See breakpoints.rs.
    pub(crate) patches: BTreeMap<u64, (u8, u32)>,
    pub(crate) watches: [Option<(u64, u8)>; 4],
    /// We started it in our own terminal. So Ctrl+C reaches both of us, and it mustn't get its copy.
    shares_terminal: bool,
    swallow_sigint: bool,
}

// ---- Ctrl+C ---------------------------------------------------------------------------------------------------------

static INTERRUPTED: AtomicBool = AtomicBool::new(false);
/// Threads that are running now. One isn't enough: it may end without a word. If there are more than these, some of them
/// will live.
static RUNNING: [AtomicI32; 64] = [const { AtomicI32::new(0) }; 64];

extern "C" fn on_sigint(_: c_int) {
    INTERRUPTED.store(true, SeqCst);
    // Here, and not after waitpid returns: the signal may come just before we start to wait.
    let before = Errno::last_raw();
    for tid in RUNNING.iter().map(|t| t.load(SeqCst)).filter(|&t| t != 0) {
        unsafe { libc::ptrace(libc::PTRACE_INTERRUPT, tid, 0, 0) };
    }
    Errno::set_raw(before);
}

/// From now on, Ctrl+C stops the program and not the debugger.
pub fn catch_ctrl_c() {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_sigint as extern "C" fn(c_int) as usize;
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

/// Forgets a Ctrl+C that nobody was waiting for.
pub fn forget_ctrl_c() {
    INTERRUPTED.store(false, SeqCst);
}

// ---- Thin wrappers --------------------------------------------------------------------------------------------------

fn ptrace(request: libc::c_uint, tid: Tid, addr: u64, data: u64) -> std::result::Result<c_long, Errno> {
    Errno::result(unsafe { libc::ptrace(request, tid, addr as *mut c_void, data as *mut c_void) })
}

/// Waits for one thread, or for any with -1.
fn wait_for(tid: Tid) -> Result<(Tid, c_int)> {
    loop {
        let mut status = 0;
        match Errno::result(unsafe { libc::waitpid(tid, &mut status, libc::__WALL) }) {
            Ok(tid) => return Ok((tid, status)),
            Err(Errno::EINTR) => {}
            Err(e) => fail!("lost the process: {}", e.desc()),
        }
    }
}

fn new_child(tid: Tid) -> Result<Tid> {
    let mut data: c_long = 0;
    ptrace(libc::PTRACE_GETEVENTMSG, tid, 0, &mut data as *mut c_long as u64)
        .map_err(|e| Error(format!("lost thread {tid}: {}", e.desc())))?;
    Ok(data as Tid)
}

fn siginfo(tid: Tid) -> Option<libc::siginfo_t> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    ptrace(libc::PTRACE_GETSIGINFO, tid, 0, &mut info as *mut _ as u64).ok().map(|_| info)
}

/// Has this thread run into something that it couldn't tell us yet?
// ANCHOR: trap_waiting
fn trap_waiting(tid: Tid) -> bool {
    waiting_signals(tid).iter().any(|i| i.si_signo == libc::SIGTRAP)
}

fn waiting_signals(tid: Tid) -> Vec<libc::siginfo_t> {
    let mut list: [libc::siginfo_t; 32] = unsafe { std::mem::zeroed() };
    let which = libc::ptrace_peeksiginfo_args { off: 0, flags: 0, nr: list.len() as i32 };
    let count = ptrace(libc::PTRACE_PEEKSIGINFO, tid, &which as *const _ as u64, list.as_mut_ptr() as u64);
    list[..(count.unwrap_or(0) as usize).min(list.len())].to_vec()
}
// ANCHOR_END: trap_waiting

/// One that we sent ourselves, see `restart`. The program must never see it.
fn is_carrier(info: &libc::siginfo_t) -> bool {
    let from_us = || unsafe { info.si_pid() } == std::process::id() as pid_t;
    info.si_signo == libc::SIGSTOP && info.si_code == libc::SI_TKILL && from_us()
}

fn open_mem(pid: Tid) -> Result<File> {
    File::options()
        .read(true)
        .write(true)
        .open(format!("/proc/{pid}/mem"))
        .map_err(|e| Error(format!("can't open the program's memory: {e}")))
}

/// A line of /proc/TID/status.
fn status_of(tid: Tid, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{tid}/status")).ok()?;
    Some(text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?.trim().to_string())
}

/// The first thread of a process can end before the others. It's a zombie then: its number stays, but it will never
/// stop again or answer.
fn is_dead(tid: Tid) -> bool {
    status_of(tid, "State").is_none_or(|s| s.starts_with(['Z', 'X']))
}

fn options(started: bool) -> u64 {
    let mut o = libc::PTRACE_O_TRACECLONE
        | libc::PTRACE_O_TRACEFORK
        | libc::PTRACE_O_TRACEVFORK
        | libc::PTRACE_O_TRACEVFORKDONE
        | libc::PTRACE_O_TRACEEXEC;
    if started {
        o |= libc::PTRACE_O_EXITKILL;
    }
    o as u64
}

impl Process {
    fn new(pid: Tid, started: bool, alive: Tid) -> Result<Process> {
        Ok(Process {
            pid,
            started,
            threads: BTreeMap::new(),
            ended: false,
            mode: Mode::Still,
            queue: VecDeque::new(),
            early: HashSet::new(),
            next_number: 1,
            mem: open_mem(alive)?,
            patches: BTreeMap::new(),
            watches: [None; 4],
            shares_terminal: started && unsafe { libc::isatty(0) } == 1,
            swallow_sigint: false,
        })
    }

    fn add_thread(&mut self, tid: Tid) {
        self.threads.insert(
            tid,
            Thread {
                number: self.next_number,
                running: false,
                signals: VecDeque::new(),
                at_signal: false,
                reported: None,
            },
        );
        self.next_number += 1;
    }

    // ---- Beginning and end ----

    /// Starts a program. It has loaded itself, but not run a single instruction. `quiet` keeps it away from our input.
    // ANCHOR: start
    pub fn start(
        program: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
        quiet: bool,
    ) -> Result<Process> {
        // Everything that needs memory happens before the fork.
        let c =
            |s: &OsStr| CString::new(s.as_bytes()).map_err(|_| Error("a zero byte in an argument".into()));
        let path = c(program.as_os_str())?;
        let argv =
            std::iter::once(Ok(path.clone())).chain(args.iter().map(|a| c(a))).collect::<Result<Vec<_>>>()?;
        let mut vars: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
        vars.extend(env.iter().cloned());
        let envp = vars
            .iter()
            .map(|(k, v)| c(&[k.as_os_str(), v.as_os_str()].join(OsStr::new("="))))
            .collect::<Result<Vec<_>>>()?;
        let pointers =
            |list: &[CString]| list.iter().map(|s| s.as_ptr()).chain([std::ptr::null()]).collect::<Vec<_>>();
        let (argv, envp) = (pointers(&argv), pointers(&envp));

        let pid = Errno::result(unsafe { libc::fork() })
            .map_err(|e| Error(format!("can't start a process: {}", e.desc())))?;
        if pid == 0 {
            unsafe {
                libc::signal(libc::SIGPIPE, libc::SIG_DFL); // Rust ignores it, and a program would inherit that
                if quiet {
                    let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
                    libc::dup2(null, 0);
                    libc::close(null);
                }
                libc::raise(libc::SIGSTOP); // wait until the debugger holds us
                libc::execve(path.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(Errno::last_raw());
            }
        }
        let mut status = 0;
        while Errno::result(unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) }) == Err(Errno::EINTR)
        {
        }
        let mut p = Process::new(pid, true, pid)?;
        ptrace(libc::PTRACE_SEIZE, pid, 0, options(true))
            .map_err(|e| Error(format!("can't control the process: {}", e.desc())))?;
        unsafe { libc::kill(pid, libc::SIGCONT) };
        p.add_thread(pid);
        loop {
            let (_, status) = wait_for(pid)?;
            if libc::WIFEXITED(status) {
                p.ended = true;
                fail!(
                    "can't start {}: {}",
                    program.display(),
                    Errno::from_raw(libc::WEXITSTATUS(status)).desc()
                );
            }
            if !libc::WIFSTOPPED(status) {
                p.ended = true;
                fail!("{} ended before it began", program.display());
            }
            if status >> 16 == libc::PTRACE_EVENT_EXEC {
                break;
            }
            let _ = ptrace(libc::PTRACE_CONT, pid, 0, 0);
        }
        p.mem = open_mem(pid)?; // the memory of before doesn't exist any more
        Ok(p)
    }
    // ANCHOR_END: start

    /// Joins a running process, with all its threads.
    pub fn join(pid: Tid) -> Result<Process> {
        let tasks = PathBuf::from(format!("/proc/{pid}/task"));
        if !tasks.exists() {
            fail!("no process {pid}");
        }
        let mut held: Vec<Tid> = Vec::new();
        let own = Some(std::process::id().to_string());
        loop {
            let before = held.len(); // a thread may start others until we hold it, so look until there are no new ones
            for entry in
                std::fs::read_dir(&tasks).map_err(|e| Error(format!("can't join {pid}: {e}")))?.flatten()
            {
                let Some(tid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
                if held.contains(&tid) {
                    continue;
                }
                match ptrace(libc::PTRACE_SEIZE, tid, 0, options(false)) {
                    Ok(_) => held.push(tid),
                    Err(Errno::ESRCH) => {} // it just ended
                    // Threads that were born since we hold their parent are ours already.
                    Err(Errno::EPERM) if status_of(tid, "TracerPid") == own => held.push(tid),
                    Err(Errno::EPERM) if is_dead(tid) => {}
                    Err(Errno::EPERM) => fail!(
                        "not permitted to join {pid}. It may belong to somebody else, or another debugger holds it, or /proc/sys/kernel/yama/ptrace_scope isn't 0"
                    ),
                    Err(e) => fail!("can't join {pid}: {}", e.desc()),
                }
            }
            if held.len() == before {
                break;
            }
        }
        held.sort();
        // The first thread may have ended long ago. Its memory can only be seen through the others then.
        let Some(&alive) = held.iter().find(|&&t| !is_dead(t)) else { fail!("process {pid} has just ended") };
        let mut p = Process::new(pid, false, alive)?;
        for tid in held {
            p.add_thread(tid);
            if let Some(t) = p.threads.get_mut(&tid) {
                t.running = true;
            }
        }
        p.stop_all()?;
        Ok(p)
    }

    /// Lets it go, as if we had never been there.
    pub fn detach(mut self) -> Result<()> {
        self.let_go()
    }

    fn let_go(&mut self) -> Result<()> {
        if self.ended {
            return Ok(());
        }
        self.stop_all()?;
        self.lift_all();
        self.watches = [None; 4];
        let tids: Vec<Tid> = self.threads.keys().copied().collect();
        for tid in tids {
            let _ = self.apply_watches(tid);
            // It must get its signals, and with what Linux said about them. Then nobody may hold it any more.
            self.mode = Mode::Still;
            loop {
                if waiting_signals(tid).iter().any(is_carrier) {
                    // One of ours is still on its way. Without us, it would stop the program for good.
                    self.set_running(tid);
                    let _ = ptrace(libc::PTRACE_CONT, tid, 0, 0);
                } else if self.threads.get(&tid).is_some_and(|t| !t.signals.is_empty() && !t.at_signal) {
                    self.restart(tid, libc::PTRACE_CONT); // sends one, see there
                } else {
                    break;
                }
                let (_, status) = wait_for(tid)?;
                if let Some(event) = self.handle(tid, status)? {
                    self.queue.push_back((tid, event));
                }
            }
            let rest: Vec<c_int> = match self.threads.get_mut(&tid) {
                Some(t) => t.signals.drain(1.min(t.signals.len())..).map(|(n, _)| n).collect(),
                None => continue,
            };
            // shortcut: if there are several, all but the first arrive without their details
            for number in rest {
                unsafe { libc::syscall(libc::SYS_tgkill, self.pid, tid, number) };
            }
            self.restart(tid, libc::PTRACE_DETACH);
        }
        self.ended = true;
        Ok(())
    }

    pub fn kill(&mut self) {
        if !self.ended {
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            while let Ok((tid, status)) = wait_for(-1) {
                if tid == self.pid && !libc::WIFSTOPPED(status) {
                    break;
                }
            }
            self.ended = true;
        }
    }

    // ---- Go and stop ----

    /// Lets all threads run. Call `wait` next.
    pub fn resume(&mut self) {
        if !self.queue.is_empty() || self.ended {
            return; // there's something to tell first
        }
        self.mode = Mode::All;
        let still: Vec<Tid> = self.threads.iter().filter(|(_, t)| !t.running).map(|(&tid, _)| tid).collect();
        for tid in still {
            self.go_on(tid);
        }
        self.note_running();
    }

    /// Tells the Ctrl+C handler which threads it can stop.
    fn note_running(&self) {
        let mut running = self.threads.iter().filter(|(_, t)| t.running).map(|(&tid, _)| tid);
        let first = running.clone().next();
        for slot in &RUNNING {
            slot.store(running.next().unwrap_or(0), SeqCst);
        }
        if let Some(tid) = first.filter(|_| INTERRUPTED.load(SeqCst)) {
            let _ = ptrace(libc::PTRACE_INTERRUPT, tid, 0, 0); // it came just before
        }
    }

    /// The next event of any thread. The others may still be running.
    pub fn wait(&mut self) -> Result<(Tid, Event)> {
        loop {
            if let Some(event) = self.queue.pop_front() {
                return Ok(event);
            }
            if self.ended {
                fail!("the program isn't running");
            }
            let (tid, status) = wait_for(-1)?;
            if let Some(event) = self.handle(tid, status)? {
                return Ok((tid, event));
            }
        }
    }

    pub fn has_events(&self) -> bool {
        !self.queue.is_empty()
    }

    /// What this thread has to tell, before its turn.
    pub fn take_event(&mut self, tid: Tid) -> Option<Event> {
        let at = self.queue.iter().position(|(t, _)| *t == tid)?;
        self.queue.remove(at).map(|(_, event)| event)
    }

    pub fn has_signals(&self, tid: Tid) -> bool {
        self.threads.get(&tid).is_some_and(|t| !t.signals.is_empty())
    }

    /// A thread that's alive. The files in /proc about a dead one are empty.
    pub fn alive(&self) -> Tid {
        self.threads.keys().copied().find(|&t| !is_dead(t)).unwrap_or(self.pid)
    }

    /// Stops every thread. What they report meanwhile is kept for `wait`.
    // ANCHOR: stop_all
    pub fn stop_all(&mut self) -> Result<()> {
        self.mode = Mode::Still;
        self.quiet_running();
        for (&tid, _) in self.threads.iter().filter(|(_, t)| t.running) {
            let _ = ptrace(libc::PTRACE_INTERRUPT, tid, 0, 0);
        }
        while self.threads.values().any(|t| t.running) {
            let Some((tid, status)) = self.wait_for_any()? else { continue };
            if let Some(event) = self.handle(tid, status)? {
                self.queue.push_back((tid, event));
            }
        }
        Ok(())
    }
    // ANCHOR_END: stop_all

    fn quiet_running(&self) {
        RUNNING.iter().for_each(|slot| slot.store(0, SeqCst));
    }

    /// Waits for any thread. But if the first one ends before the others, Linux says nothing until all are done. So as
    /// long as we count on it, we also have to look. `None`: look again.
    // ANCHOR: wait_for_any
    fn wait_for_any(&mut self) -> Result<Option<(Tid, c_int)>> {
        if !self.threads.get(&self.pid).is_some_and(|t| t.running) {
            return wait_for(-1).map(Some);
        }
        let mut status = 0;
        match Errno::result(unsafe { libc::waitpid(-1, &mut status, libc::__WALL | libc::WNOHANG) }) {
            Ok(0) if is_dead(self.pid) => {
                self.threads.remove(&self.pid);
            }
            Ok(0) => std::thread::sleep(std::time::Duration::from_micros(20)),
            Ok(tid) => return Ok(Some((tid, status))),
            Err(Errno::EINTR) => {}
            Err(e) => fail!("lost the process: {}", e.desc()),
        }
        Ok(None)
    }
    // ANCHOR_END: wait_for_any

    /// One instruction of one thread, while all others stand still. A waiting signal is only passed on if `deliver`.
    pub fn step(&mut self, tid: Tid, deliver: bool) -> Result<Event> {
        let Some(thread) = self.threads.get_mut(&tid) else { fail!("that thread has ended") };
        thread.reported = None;
        // If the first thread ends itself with this instruction, nobody will tell us.
        let regs = self.regs(tid)?;
        let mut code = [0; 2];
        let may_vanish = tid == self.pid
            && self.threads.len() > 1
            && regs.rax == libc::SYS_exit as u64
            && self.read(regs.rip, &mut code).is_ok()
            && code == [0x0f, 0x05];
        self.mode = Mode::Step(tid);
        if deliver {
            self.restart(tid, libc::PTRACE_SINGLESTEP);
        } else {
            self.set_running(tid);
            let _ = ptrace(libc::PTRACE_SINGLESTEP, tid, 0, 0);
        }
        self.note_running();
        let result = loop {
            if may_vanish {
                let Some((tid, status)) = self.wait_for_any()? else {
                    if !self.threads.contains_key(&tid) {
                        break Event::ThreadExited;
                    }
                    continue;
                };
                if let Some(event) = self.handle(tid, status)? {
                    break event;
                }
                continue;
            }
            let (tid, status) = wait_for(tid)?;
            if let Some(event) = self.handle(tid, status)? {
                break event;
            }
        };
        self.quiet_running();
        self.mode = Mode::Still;
        Ok(result)
    }

    fn set_running(&mut self, tid: Tid) {
        if let Some(t) = self.threads.get_mut(&tid) {
            t.running = true;
        }
    }

    /// After a stop that isn't worth telling: the thread does what it was doing.
    fn go_on(&mut self, tid: Tid) {
        match self.mode {
            Mode::All => {
                if let Some(t) = self.threads.get_mut(&tid) {
                    t.reported = None;
                }
                self.restart(tid, libc::PTRACE_CONT);
            }
            // Signals wait until the step is done.
            Mode::Step(t) if t == tid => {
                self.set_running(tid);
                let _ = ptrace(libc::PTRACE_SINGLESTEP, tid, 0, 0);
            }
            _ => {}
        }
    }

    /// Lets a thread go on, and gives it the first of its signals.
    ///
    /// Linux only accepts a signal from us if the thread stands still *because of* a signal. If it doesn't, we send it one
    /// ourselves, and swap it for the right one when it arrives. The same if there are more: each needs a stop of its own.
    // ANCHOR: restart
    fn restart(&mut self, tid: Tid, request: libc::c_uint) {
        let pid = self.pid;
        let carrier = || unsafe { libc::syscall(libc::SYS_tgkill, pid, tid, libc::SIGSTOP) };
        let Some(thread) = self.threads.get_mut(&tid) else { return };
        // All of these can fail only if the thread was killed just now. Then waitpid will tell us.
        thread.running = true;
        if !thread.at_signal && !thread.signals.is_empty() {
            carrier();
            let _ = ptrace(libc::PTRACE_CONT, tid, 0, 0);
            return;
        }
        let Some((number, info)) = thread.signals.pop_front() else {
            let _ = ptrace(request, tid, 0, 0);
            return;
        };
        if let Some(info) = info {
            let _ = ptrace(libc::PTRACE_SETSIGINFO, tid, 0, &info as *const _ as u64);
        }
        if !thread.signals.is_empty() {
            carrier();
        }
        let _ = ptrace(request, tid, 0, number as u64);
    }
    // ANCHOR_END: restart

    // ---- What a stop means ----

    fn handle(&mut self, tid: Tid, status: c_int) -> Result<Option<Event>> {
        if !libc::WIFSTOPPED(status) {
            self.threads.remove(&tid);
            if tid == self.pid {
                self.ended = true;
                self.threads.clear();
                self.quiet_running();
                return Ok(Some(if libc::WIFEXITED(status) {
                    Event::Exited(libc::WEXITSTATUS(status))
                } else {
                    Event::Killed(libc::WTERMSIG(status))
                }));
            }
            if self.mode == Mode::All {
                self.note_running();
            }
            return Ok((self.mode == Mode::Step(tid)).then_some(Event::ThreadExited));
        }
        let Some(thread) = self.threads.get_mut(&tid) else {
            self.early.insert(tid);
            return Ok(None);
        };
        thread.running = false;
        thread.at_signal = status >> 16 == 0;
        match status >> 16 {
            0 => return self.handle_signal(tid, libc::WSTOPSIG(status)),
            libc::PTRACE_EVENT_CLONE => {
                let new = new_child(tid)?;
                // While we were joining, we may have found it by ourselves.
                if !self.threads.contains_key(&new) && self.first_stop(new)? {
                    self.add_thread(new);
                    self.apply_watches(new)?;
                    self.go_on(new);
                }
                self.go_on(tid);
                if self.mode == Mode::All {
                    self.note_running();
                }
            }
            libc::PTRACE_EVENT_FORK => {
                let child = new_child(tid)?;
                if self.first_stop(child)? {
                    // The child has a copy of our memory, and of our `int3`. Nobody would catch it there.
                    if let Ok(mem) = open_mem(child) {
                        for (&addr, &(byte, _)) in &self.patches {
                            let _ = mem.write_all_at(&[byte], addr);
                        }
                    }
                    let _ = ptrace(libc::PTRACE_DETACH, child, 0, 0);
                }
                self.go_on(tid);
            }
            libc::PTRACE_EVENT_VFORK => return self.handle_vfork(tid),
            libc::PTRACE_EVENT_EXEC => {
                self.threads.clear();
                self.early.clear();
                self.queue.clear();
                self.patches.clear(); // they were in memory that's gone
                self.watches = [None; 4];
                self.next_number = 1;
                self.add_thread(self.pid);
                self.mem = open_mem(self.pid)?;
                return Ok(Some(Event::Exec));
            }
            EVENT_STOP if libc::WSTOPSIG(status) == libc::SIGTRAP && self.mode != Mode::Still => {
                if INTERRUPTED.swap(false, SeqCst) {
                    self.swallow_sigint = self.shares_terminal;
                    return Ok(Some(Event::Interrupted));
                }
                self.go_on(tid);
            }
            EVENT_STOP if self.mode == Mode::Still && trap_waiting(tid) => {
                // It hit an `int3` just before we asked it to stop, and Linux reports our request first. If we left it at
                // that, and removed the breakpoint, the signal would come later, and nobody would know what it means.
                // With a signal waiting, it can't run a single instruction before it stops again.
                thread.running = true;
                let _ = ptrace(libc::PTRACE_CONT, tid, 0, 0);
            }
            // shortcut: a program that's stopped by SIGSTOP or Ctrl+Z goes on at once; PTRACE_LISTEN could keep it stopped
            _ => self.go_on(tid),
        }
        Ok(None)
    }

    /// Makes sure that a new thread or child has made its first stop. `false` if it's dead already.
    fn first_stop(&mut self, tid: Tid) -> Result<bool> {
        Ok(self.early.remove(&tid) || libc::WIFSTOPPED(wait_for(tid)?.1))
    }

    /// A child of `vfork` runs in *our* program's memory until it starts another program, and its parent waits for that.
    // ANCHOR: vfork
    fn handle_vfork(&mut self, tid: Tid) -> Result<Option<Event>> {
        let mode = self.mode;
        let child = new_child(tid)?;
        self.stop_all()?; // the others would run past places where the `int3` is missing
        self.lift_all();
        if self.first_stop(child)? {
            let _ = ptrace(libc::PTRACE_DETACH, child, 0, 0);
        }
        let _ = ptrace(libc::PTRACE_CONT, tid, 0, 0);
        loop {
            let (_, status) = wait_for(tid)?;
            if !libc::WIFSTOPPED(status) {
                return self.handle(tid, status);
            }
            if status >> 16 == libc::PTRACE_EVENT_VFORK_DONE {
                break;
            }
            let signal = if status >> 16 == 0 { libc::WSTOPSIG(status) } else { 0 };
            let _ = ptrace(libc::PTRACE_CONT, tid, 0, signal as u64);
        }
        self.restore_all();
        match mode {
            Mode::All => self.resume(),
            Mode::Step(_) => {
                self.mode = mode;
                self.go_on(tid);
            }
            Mode::Still => {}
        }
        Ok(None)
    }
    // ANCHOR_END: vfork

    // ANCHOR: signal
    fn handle_signal(&mut self, tid: Tid, number: c_int) -> Result<Option<Event>> {
        let info = siginfo(tid);
        let code = info.map_or(0, |i| i.si_code);
        if info.as_ref().is_some_and(is_carrier) {
            self.go_on(tid); // our own, see `restart`
            return Ok(None);
        }
        if number == libc::SIGTRAP {
            if code == libc::SI_KERNEL {
                let mut regs = self.regs(tid)?;
                let addr = regs.rip.wrapping_sub(1); // the processor has already gone past the `int3`
                // The program may have an `int3` of its own at the same place. If it runs during a step, it's that one.
                let own = |byte: u8| byte == 0xCC && self.mode == Mode::Step(tid);
                if self.patches.get(&addr).is_some_and(|&(byte, _)| !own(byte)) {
                    regs.rip = addr;
                    self.set_regs(tid, &regs)?;
                    return Ok(Some(Event::Breakpoint(addr)));
                }
                // An `int3` of its own. That's the program's business.
            } else if [libc::TRAP_TRACE, libc::TRAP_HWBKPT, libc::TRAP_BRKPT, libc::SIGTRAP].contains(&code) {
                // The third one is misleading: it's how a step over a system call ends, and not our `int3`. The last one
                // means that the step has led into a signal handler.
                if code == libc::SIGTRAP
                    && let Some(t) = self.threads.get_mut(&tid)
                {
                    t.at_signal = false; // looks like one, but Linux would throw away what we hand over here
                }
                let slots = self.watch_hits(tid);
                if !slots.is_empty() {
                    return Ok(Some(Event::Watch(slots)));
                }
                if self.mode == Mode::Step(tid) {
                    return Ok(Some(Event::Step));
                }
                self.go_on(tid);
                return Ok(None);
            }
        }
        if number == libc::SIGINT && code == libc::SI_KERNEL && self.shares_terminal {
            // Ctrl+C reached both of us.
            if std::mem::take(&mut self.swallow_sigint) {
                self.go_on(tid);
                return Ok(None);
            }
            if INTERRUPTED.swap(false, SeqCst) {
                return Ok(Some(Event::Interrupted));
            }
        }
        if let Some(thread) = self.threads.get_mut(&tid) {
            thread.signals.push_back((number, info));
        }
        use libc::*;
        if matches!(number, SIGSEGV | SIGBUS | SIGILL | SIGFPE | SIGABRT | SIGTRAP | SIGSYS) {
            let by_an_address = code > 0 && code != SI_KERNEL && matches!(number, SIGSEGV | SIGBUS);
            let addr = info.filter(|_| by_an_address).map(|i| unsafe { i.si_addr() } as u64);
            return Ok(Some(Event::Signal { number, addr }));
        }
        self.go_on(tid);
        Ok(None)
    }
    // ANCHOR_END: signal

    // ---- Memory and registers ----

    /// What's in the program's memory, as the program would see it without us.
    pub fn read(&self, addr: u64, buf: &mut [u8]) -> Result<()> {
        self.read_raw(addr, buf)?;
        self.hide(addr, buf);
        Ok(())
    }

    pub(crate) fn read_raw(&self, addr: u64, buf: &mut [u8]) -> Result<()> {
        self.mem
            .read_exact_at(buf, addr)
            .map_err(|_| Error(format!("can't read {} bytes at {addr:#x}", buf.len())))
    }

    pub(crate) fn write(&self, addr: u64, bytes: &[u8]) -> Result<()> {
        self.mem.write_all_at(bytes, addr).map_err(|_| Error(format!("can't write at {addr:#x}")))
    }

    pub fn read_u64(&self, addr: u64) -> Result<u64> {
        let mut b = [0; 8];
        self.read(addr, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    pub fn regs(&self, tid: Tid) -> Result<Regs> {
        let mut regs: Regs = unsafe { std::mem::zeroed() };
        ptrace(libc::PTRACE_GETREGS, tid, 0, &mut regs as *mut _ as u64)
            .map_err(|e| Error(format!("can't read the registers: {}", e.desc())))?;
        Ok(regs)
    }

    /// xmm0 to xmm15
    pub fn vector_registers(&self, tid: Tid) -> Result<[u128; 16]> {
        let mut regs: libc::user_fpregs_struct = unsafe { std::mem::zeroed() };
        ptrace(libc::PTRACE_GETFPREGS, tid, 0, &mut regs as *mut _ as u64)
            .map_err(|e| Error(format!("can't read the registers: {}", e.desc())))?;
        let mut all = [0; 16];
        for (value, four) in all.iter_mut().zip(regs.xmm_space.as_chunks::<4>().0) {
            *value = four.iter().rev().fold(0, |n, &part| n << 32 | part as u128);
        }
        Ok(all)
    }

    pub fn set_regs(&self, tid: Tid, regs: &Regs) -> Result<()> {
        ptrace(libc::PTRACE_SETREGS, tid, 0, regs as *const _ as u64)
            .map_err(|e| Error(format!("can't change the registers: {}", e.desc())))?;
        Ok(())
    }

    // ---- Debug registers ----

    fn poke_debug_register(&self, tid: Tid, number: usize, value: u64) -> std::result::Result<c_long, Errno> {
        let offset = std::mem::offset_of!(libc::user, u_debugreg) + number * 8;
        ptrace(libc::PTRACE_POKEUSER, tid, offset as u64, value)
    }

    /// Watches 1, 2, 4 or 8 bytes for writes, in all threads. `None` switches the slot off.
    pub fn set_watch(&mut self, slot: usize, watch: Option<(u64, u8)>) -> Result<()> {
        self.watches[slot] = watch;
        for &tid in self.threads.keys() {
            self.apply_watches(tid)?;
        }
        Ok(())
    }

    // ANCHOR: debug_registers
    fn apply_watches(&self, tid: Tid) -> Result<()> {
        let mut control = 0;
        let set = |number, value| self.poke_debug_register(tid, number, value);
        let result = (|| {
            set(7, 0)?; // all off, while we change the addresses
            for (i, watch) in self.watches.iter().enumerate() {
                let Some((addr, len)) = *watch else { continue };
                set(i, addr)?;
                let size = match len {
                    1 => 0b00,
                    2 => 0b01,
                    8 => 0b10,
                    _ => 0b11,
                };
                control |= 1 << (i * 2); // on, for this thread
                control |= (size << 2 | 0b01) << (16 + i * 4); // 0b01: stop at writes
            }
            if control != 0 { set(7, control) } else { Ok(0) }
        })();
        match result {
            Ok(_) | Err(Errno::ESRCH) => Ok(()),
            Err(e) => fail!("the processor's debug registers aren't available: {}", e.desc()),
        }
    }
    // ANCHOR_END: debug_registers

    /// Which debug registers made this thread stop? One instruction can write to several places.
    fn watch_hits(&self, tid: Tid) -> Vec<usize> {
        let offset = std::mem::offset_of!(libc::user, u_debugreg) + 6 * 8;
        let status = unsafe { libc::ptrace(libc::PTRACE_PEEKUSER, tid, offset, 0) };
        let slots: Vec<usize> =
            (0..4).filter(|&i| status >> i & 1 == 1 && self.watches[i].is_some()).collect();
        if !slots.is_empty() {
            let _ = self.poke_debug_register(tid, 6, 0); // the processor never clears it
        }
        slots
    }
}

impl Drop for Process {
    /// However we end: no `int3` stays behind in a program that lives on.
    fn drop(&mut self) {
        if self.started {
            self.kill();
        } else {
            let _ = self.let_go();
        }
    }
}

pub fn signal_name(number: c_int) -> String {
    use libc::*;
    let known = [
        (SIGHUP, "SIGHUP"),
        (SIGINT, "SIGINT"),
        (SIGQUIT, "SIGQUIT"),
        (SIGILL, "SIGILL"),
        (SIGTRAP, "SIGTRAP"),
        (SIGABRT, "SIGABRT"),
        (SIGBUS, "SIGBUS"),
        (SIGFPE, "SIGFPE"),
        (SIGKILL, "SIGKILL"),
        (SIGUSR1, "SIGUSR1"),
        (SIGSEGV, "SIGSEGV"),
        (SIGUSR2, "SIGUSR2"),
        (SIGPIPE, "SIGPIPE"),
        (SIGALRM, "SIGALRM"),
        (SIGTERM, "SIGTERM"),
        (SIGSYS, "SIGSYS"),
    ];
    known
        .iter()
        .find(|(n, _)| *n == number)
        .map_or_else(|| format!("signal {number}"), |(_, name)| name.to_string())
}
