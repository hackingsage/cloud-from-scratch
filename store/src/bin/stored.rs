//! A server for `redis-cli`:  stored [--port 7000] FILE
//!
//! Only for this machine (127.0.0.1), because it has no password.

use runtime::net::{TcpListener, TcpStream};
use runtime::{Receiver, Sender, block_on, channel, sleep, spawn, unblock};
use std::collections::VecDeque;
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::task::Poll;
use std::time::Duration;
use store::resp::{self, Answer, Request};
use store::{Error, Store, Tx, View};

const MOST_CLIENTS: usize = 1000;
/// Commands that wait in `MULTI`, and their bytes
const MOST_WAITING: usize = 1000;
const MOST_BYTES: usize = 64 << 20;
/// Positions of `SCAN`, for each connection
const MOST_POSITIONS: usize = 64;
/// The writer takes at most so many jobs at once.
const MOST_JOBS: usize = 256;
/// Answers are sent when there are so many bytes. And `EXEC` doesn't answer with much more than the second.
const SEND_AT: usize = 1 << 20;
const MOST_ANSWER: usize = 64 << 20;

// ---- What can one ask? ----

enum Command {
    Ping(Option<Vec<u8>>),
    Get(Vec<u8>),
    Set(Vec<u8>, Vec<u8>),
    Del(Vec<Vec<u8>>),
    Exists(Vec<Vec<u8>>),
    Incr(Vec<u8>),
    DbSize,
    Scan {
        position: u64,
        count: usize,
    },
    Multi,
    Exec,
    Discard,
    /// What redis-cli and its benchmark want to know at the beginning
    About(Answer),
}

fn error(text: impl Into<String>) -> Answer {
    Answer::Error(format!("ERR {}", text.into()))
}

fn understand(mut request: Request) -> Result<Command, Answer> {
    let name = String::from_utf8_lossy(&request.remove(0)).to_ascii_uppercase();
    let wrong_count =
        || error(format!("wrong number of arguments for '{}' command", name.to_ascii_lowercase()));
    let mut parts = request.into_iter();
    let mut next = || parts.next().ok_or_else(wrong_count);
    let command = match &name[..] {
        "PING" => Command::Ping(next().ok()),
        "GET" => Command::Get(next()?),
        "SET" => Command::Set(next()?, next()?),
        "INCR" => Command::Incr(next()?),
        "DEL" => Command::Del(std::iter::once(next()?).chain(parts.by_ref()).collect()),
        "EXISTS" => Command::Exists(std::iter::once(next()?).chain(parts.by_ref()).collect()),
        "DBSIZE" => Command::DbSize,
        "SCAN" => {
            let number = |b: Vec<u8>| std::str::from_utf8(&b).ok().and_then(|t| t.parse().ok());
            let position = number(next()?).ok_or_else(|| error("invalid cursor"))?;
            let count = match next().ok() {
                None => 10,
                Some(word) if word.eq_ignore_ascii_case(b"COUNT") => number(next()?)
                    .filter(|n| *n > 0)
                    .ok_or_else(|| error("value is not an integer or out of range"))?,
                Some(_) => return Err(error("SCAN only knows COUNT")),
            };
            Command::Scan { position, count: count.min(1000) as usize }
        }
        "MULTI" => Command::Multi,
        "EXEC" => Command::Exec,
        "DISCARD" => Command::Discard,
        "COMMAND" | "CONFIG" => {
            parts.by_ref().for_each(drop);
            Command::About(Answer::List(Vec::new()))
        }
        "INFO" => {
            parts.by_ref().for_each(drop);
            Command::About(Answer::Bytes(b"# Server\r\nserver_name:stored\r\n".to_vec()))
        }
        _ => return Err(error(format!("unknown command '{}'", name.chars().take(50).collect::<String>()))),
    };
    if parts.next().is_some() { Err(wrong_count()) } else { Ok(command) }
}

impl Command {
    fn writes(&self) -> bool {
        matches!(self, Command::Set(..) | Command::Del(_) | Command::Incr(_))
    }
}

/// A view or a transaction
trait Look {
    fn has(&self, key: &[u8]) -> Result<bool, Error>;
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Error>;
    fn len(&self) -> u64;
}

impl Look for View {
    fn has(&self, key: &[u8]) -> Result<bool, Error> {
        View::has(self, key)
    }
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        View::get(self, key)
    }
    fn len(&self) -> u64 {
        View::len(self)
    }
}

impl Look for Tx {
    fn has(&self, key: &[u8]) -> Result<bool, Error> {
        Tx::has(self, key)
    }
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        Tx::get(self, key)
    }
    fn len(&self) -> u64 {
        Tx::len(self)
    }
}

fn read(command: &Command, from: &impl Look) -> Result<Answer, Error> {
    Ok(match command {
        Command::Ping(None) => Answer::Simple("PONG"),
        Command::Ping(Some(text)) => Answer::Bytes(text.clone()),
        Command::Get(key) => from.get(key)?.map_or(Answer::Nothing, Answer::Bytes),
        Command::Exists(keys) => {
            let mut count = 0;
            for key in keys {
                count += from.has(key)? as i64;
            }
            Answer::Number(count)
        }
        Command::DbSize => Answer::Number(from.len() as i64),
        Command::About(answer) => answer.clone(),
        _ => error("this doesn't work here"),
    })
}

fn write(command: &Command, tx: &mut Tx) -> Result<Answer, Error> {
    Ok(match command {
        Command::Set(key, value) => {
            tx.set(key, value)?;
            Answer::Simple("OK")
        }
        Command::Del(keys) => {
            let mut count = 0;
            for key in keys {
                count += tx.remove(key)? as i64;
            }
            Answer::Number(count)
        }
        Command::Incr(key) => {
            let number = match tx.get(key)? {
                None => Some(0),
                Some(value) => std::str::from_utf8(&value).ok().and_then(|t| t.parse::<i64>().ok()),
            };
            let Some(number) = number.and_then(|n| n.checked_add(1)) else {
                return Ok(error("value is not an integer or out of range"));
            };
            tx.set(key, number.to_string().as_bytes())?;
            Answer::Number(number)
        }
        _ => read(command, tx)?,
    })
}

// ---- The one who writes ----

/// What one client wants to have written: one transaction after the other, each with one command or all of an `EXEC`
struct Job {
    transactions: Vec<Transaction>,
    answers: Sender<Vec<Answer>>,
}

enum Transaction {
    One(Command),
    All(Vec<Command>),
}

// ANCHOR: writer
/// The only task that writes. While the disk saves, new jobs arrive. They all share the next wait.
async fn writer(store: Store, mut jobs: Receiver<Job>) {
    while let Some(first) = jobs.recv().await {
        let mut all = vec![first];
        std::future::poll_fn(|cx| {
            while all.len() < MOST_JOBS
                && let Poll::Ready(Some(job)) = jobs.poll_recv(cx)
            {
                all.push(job);
            }
            Poll::Ready(())
        })
        .await;
        let store = store.clone();
        let done = unblock(move || write_all(&store, all)).await;
        for (answers, to) in done.expect("writing doesn't panic") {
            let _ = to.send(answers).await; // the client may be gone
        }
    }
}

fn write_all(store: &Store, jobs: Vec<Job>) -> Vec<(Vec<Answer>, Sender<Vec<Answer>>)> {
    // First everything into the log...
    let waiting: Vec<_> = jobs
        .into_iter()
        .map(|job| (job.transactions.iter().map(|t| append(store, t)).collect::<Vec<_>>(), job.answers))
        .collect();
    // ...and then one wait, which is enough for all. Only now there are answers.
    let finish = |result: Result<(Answer, store::Saving), Answer>| match result {
        Ok((answer, saving)) => saving.wait().map_or_else(|e| error(e.to_string()), |()| answer),
        Err(answer) => answer,
    };
    waiting.into_iter().map(|(results, to)| (results.into_iter().map(finish).collect(), to)).collect()
}
// ANCHOR_END: writer

/// If it fails, nothing of it has happened.
fn append(store: &Store, transaction: &Transaction) -> Result<(Answer, store::Saving), Answer> {
    let failed = |e: Error| error(e.to_string());
    let mut tx = store.write().map_err(failed)?;
    let answer = match transaction {
        Transaction::One(command) => write(command, &mut tx).map_err(failed)?,
        Transaction::All(commands) => {
            let (mut answers, mut size) = (Vec::new(), 0);
            for command in commands {
                let answer = match write(command, &mut tx) {
                    Ok(answer) => answer,
                    Err(Error::TooLong) => error(Error::TooLong.to_string()), // only this one, as in Redis
                    Err(e) => return Err(failed(e)),
                };
                size += if let Answer::Bytes(b) = &answer { b.len() } else { 0 };
                if size > MOST_ANSWER {
                    return Err(error("the answers are too long, so nothing was changed"));
                }
                answers.push(answer);
            }
            Answer::List(answers)
        }
    };
    Ok((answer, tx.append().map_err(failed)?))
}

// ---- One client ----

struct Client {
    store: Store,
    jobs: Sender<Job>,
    out: Vec<u8>,
    /// Writing commands that haven't gone to the writer yet
    writes: Vec<Transaction>,
    /// After `MULTI`: what has come since then, how many bytes that were, and whether something was wrong with it
    multi: Option<(Vec<Command>, usize, bool)>,
    /// `SCAN` gives out numbers. This is the last key of each.
    positions: VecDeque<(u64, Vec<u8>)>,
    next_position: u64,
}

impl Client {
    async fn serve(mut self, stream: TcpStream) -> std::io::Result<()> {
        let (mut bytes, mut space) = (Vec::new(), vec![0; 64 << 10]);
        loop {
            let count = stream.read(&mut space).await?;
            if count == 0 {
                return Ok(());
            }
            bytes.extend(&space[..count]);
            let mut done = 0;
            let wrong = loop {
                match resp::parse(&bytes[done..]) {
                    Ok(Some((request, length))) => {
                        done += length;
                        if !request.is_empty() {
                            self.request(request).await;
                        }
                        if self.out.len() >= SEND_AT {
                            stream.write_all(&std::mem::take(&mut self.out)).await?;
                        }
                    }
                    Ok(None) => break None,
                    Err(wrong) => break Some(wrong),
                }
            };
            bytes.drain(..done);
            self.flush().await;
            if let Some(resp::Wrong(text)) = wrong {
                Answer::Error(format!("ERR Protocol error: {text}")).write(&mut self.out);
                return stream.write_all(&self.out).await;
            }
            stream.write_all(&std::mem::take(&mut self.out)).await?;
        }
    }

    /// Writing commands that follow each other go to the writer together. So they share a wait, too.
    async fn flush(&mut self) {
        if self.writes.is_empty() {
            return;
        }
        let transactions = std::mem::take(&mut self.writes);
        let count = transactions.len();
        let (to, mut from) = channel(1);
        let sent = self.jobs.send(Job { transactions, answers: to }).await.is_ok();
        let answers = if sent { from.recv().await } else { None };
        answers
            .unwrap_or(vec![error("the writer is gone"); count])
            .iter()
            .for_each(|a| a.write(&mut self.out));
    }

    async fn request(&mut self, request: Request) {
        let size: usize = request.iter().map(Vec::len).sum();
        let command = understand(request);
        if let Some((waiting, bytes, bad)) = &mut self.multi {
            *bytes = bytes.saturating_add(size);
            let answer = match command {
                Ok(Command::Exec) => {
                    let (commands, _, bad) = self.multi.take().expect("it's there");
                    if !bad {
                        return self.writes.push(Transaction::All(commands));
                    }
                    Answer::Error("EXECABORT Transaction discarded because of previous errors.".into())
                }
                Ok(Command::Discard) => {
                    self.multi = None;
                    Answer::Simple("OK")
                }
                Ok(Command::Multi) => error("MULTI calls can not be nested"),
                Ok(Command::Scan { .. }) => {
                    *bad = true;
                    error("SCAN doesn't work in MULTI")
                }
                Ok(_) if waiting.len() >= MOST_WAITING || *bytes > MOST_BYTES => {
                    *bad = true;
                    waiting.clear(); // nothing of it will happen, so it needs no memory
                    error("too much in MULTI")
                }
                Ok(command) => {
                    waiting.push(command);
                    Answer::Simple("QUEUED")
                }
                Err(answer) => {
                    *bad = true;
                    answer
                }
            };
            return answer.write(&mut self.out);
        }
        match command {
            Ok(command) if command.writes() => self.writes.push(Transaction::One(command)),
            command => {
                self.flush().await; // in the order of the questions, and a client sees its own changes
                command.and_then(|c| self.answer(c)).unwrap_or_else(|e| e).write(&mut self.out);
            }
        }
    }

    /// shortcut: reading happens right here. A page that isn't in memory holds up this thread, so use `unblock` for stores that
    /// are much larger than the cache
    fn answer(&mut self, command: Command) -> Result<Answer, Answer> {
        let failed = |e: Error| error(e.to_string());
        match command {
            Command::Multi => {
                self.multi = Some((Vec::new(), 0, false));
                Ok(Answer::Simple("OK"))
            }
            Command::Exec => Err(error("EXEC without MULTI")),
            Command::Discard => Err(error("DISCARD without MULTI")),
            Command::Scan { position, count } => self.scan(position, count),
            Command::Ping(_) | Command::About(_) => read(&command, &Empty).map_err(failed),
            command => read(&command, &self.store.read().map_err(failed)?).map_err(failed),
        }
    }

    fn scan(&mut self, position: u64, count: usize) -> Result<Answer, Answer> {
        let from = match position {
            0 => Unbounded,
            _ => {
                let at = self.positions.iter().position(|(n, _)| *n == position);
                Excluded(
                    self.positions
                        .remove(at.ok_or(error("this cursor is too old. Begin again with 0"))?)
                        .unwrap()
                        .1,
                )
            }
        };
        let view = self.store.read().map_err(|e| error(e.to_string()))?;
        let mut keys = Vec::new();
        for key in view.keys((from.as_ref().map(|k| &k[..]), Unbounded)).take(count) {
            keys.push(key.map_err(|e| error(e.to_string()))?);
        }
        let mut next = 0;
        if keys.len() == count
            && let Some(last) = keys.last()
        {
            self.next_position += 1;
            next = self.next_position;
            self.positions.push_back((next, last.clone()));
            if self.positions.len() > MOST_POSITIONS {
                self.positions.pop_front();
            }
        }
        let keys = keys.into_iter().map(Answer::Bytes).collect();
        Ok(Answer::List(vec![Answer::Bytes(next.to_string().into_bytes()), Answer::List(keys)]))
    }
}

/// For commands that don't look into the store
struct Empty;

impl Look for Empty {
    fn has(&self, _: &[u8]) -> Result<bool, Error> {
        Ok(false)
    }
    fn get(&self, _: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        Ok(None)
    }
    fn len(&self) -> u64 {
        0
    }
}

async fn serve(listener: TcpListener, store: Store) {
    let (jobs, receiver) = channel(MOST_JOBS);
    spawn(writer(store.clone(), receiver));
    let clients = Arc::new(AtomicUsize::new(0));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            // Most likely, there are too many open files. Some will be closed soon.
            sleep(Duration::from_millis(10)).await;
            continue;
        };
        let _ = stream.set_nodelay(true);
        let clients = clients.clone();
        let client = Client {
            store: store.clone(),
            jobs: jobs.clone(),
            out: Vec::new(),
            writes: Vec::new(),
            multi: None,
            positions: VecDeque::new(),
            next_position: 0,
        };
        spawn(async move {
            if clients.fetch_add(1, Relaxed) < MOST_CLIENTS {
                let _ = client.serve(stream).await; // the client is gone. That's its own business
            } else {
                let _ = stream.write_all(b"-ERR max number of clients reached\r\n").await;
            }
            clients.fetch_sub(1, Relaxed);
        });
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut port, mut file) = (7000, None);
    while let Some(arg) = args.next() {
        match &arg[..] {
            "--port" => port = args.next().and_then(|p| p.parse().ok()).unwrap_or_else(|| usage()),
            _ if arg.starts_with('-') || file.is_some() => usage(),
            _ => file = Some(arg),
        }
    }
    let file: String = file.unwrap_or_else(|| usage());
    let fail = |what: &str, e: &dyn std::fmt::Display| -> ! {
        eprintln!("stored: {what}: {e}");
        std::process::exit(1)
    };
    let store = Store::open(&file).unwrap_or_else(|e| fail(&file, &e));
    block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| fail("port", &e));
        let address = listener.local_addr().unwrap_or_else(|e| fail("port", &e));
        println!("{file} on {address}");
        serve(listener, store).await;
    });
}

fn usage() -> ! {
    eprintln!("usage: stored [--port 7000] FILE");
    std::process::exit(2)
}
