//! `stored`, asked by the real `redis-cli`, and by clients that don't behave.

mod common;

use common::{fresh, within};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

pub struct Server {
    child: Child,
    port: u16,
}

impl Server {
    fn start(file: &Path) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_stored"))
            .args(["--port", "0"])
            .arg(file)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let port =
            line.trim().rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or_else(|| panic!("{line}"));
        Server { child, port }
    }

    fn new(test: &str) -> Server {
        Server::start(&fresh(test).join("s"))
    }

    fn cli(&self, args: &[&str]) -> String {
        let out =
            Command::new("redis-cli").args(["--no-raw", "-p", &self.port.to_string()]).args(args).output();
        let out = out.expect("redis-cli");
        String::from_utf8_lossy(&out.stdout).trim_end().to_string() + &String::from_utf8_lossy(&out.stderr)
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
        stream
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn request(parts: &[&[u8]]) -> Vec<u8> {
    let mut bytes = format!("*{}\r\n", parts.len()).into_bytes();
    for part in parts {
        bytes.extend(format!("${}\r\n", part.len()).as_bytes());
        bytes.extend(*part);
        bytes.extend(b"\r\n");
    }
    bytes
}

/// Sends this, and must get exactly that.
fn ask(stream: &mut TcpStream, question: &[u8], answer: &[u8]) {
    stream.write_all(question).unwrap();
    let mut space = vec![0; answer.len()];
    stream.read_exact(&mut space).unwrap();
    assert_eq!(String::from_utf8_lossy(&space), String::from_utf8_lossy(answer));
}

#[test]
fn redis_cli_says() {
    within(300, || {
        let server = Server::new("redis_cli_says");
        let long_key = "k".repeat(1025);
        let all: &[(&[&str], &str)] = &[
            (&["PING"], "PONG"),
            (&["ping", "hello"], "\"hello\""),
            (&["GET", "a"], "(nil)"),
            (&["SET", "a", "1"], "OK"),
            (&["GET", "a"], "\"1\""),
            (&["set", "b", ""], "OK"),
            (&["GET", "b"], "\"\""),
            (&["EXISTS", "a", "b", "c", "a"], "(integer) 3"),
            (&["DBSIZE"], "(integer) 2"),
            (&["INCR", "a"], "(integer) 2"),
            (&["INCR", "new"], "(integer) 1"),
            (&["INCR", "b"], "(error) ERR value is not an integer or out of range"),
            (&["SET", "most", "9223372036854775807"], "OK"),
            (&["INCR", "most"], "(error) ERR value is not an integer or out of range"),
            (&["GET", "most"], "\"9223372036854775807\""),
            (&["DEL", "a", "b", "c"], "(integer) 2"),
            (&["DEL", "a"], "(integer) 0"),
            (&["GET"], "(error) ERR wrong number of arguments for 'get' command"),
            (&["SET", "a", "1", "EX", "5"], "(error) ERR wrong number of arguments for 'set' command"),
            (&["LPUSH", "a", "1"], "(error) ERR unknown command 'LPUSH'"),
            (&["SET", &long_key, "1"], "(error) ERR the key or the value is too long"),
            (&["EXEC"], "(error) ERR EXEC without MULTI"),
            (&["SCAN", "77"], "(error) ERR this cursor is too old. Begin again with 0"),
            (&["SCAN", "0", "MATCH", "x"], "(error) ERR SCAN only knows COUNT"),
            (&["DBSIZE"], "(integer) 2"),
        ];
        for (args, expected) in all {
            assert_eq!(server.cli(args), *expected, "{args:?}");
        }
    })
}

#[test]
fn is_there_after_a_restart() {
    within(300, || {
        let path = fresh("is_there_after_a_restart").join("s");
        let server = Server::start(&path);
        assert_eq!(server.cli(&["SET", "a", "still here"]), "OK");
        let second =
            Command::new(env!("CARGO_BIN_EXE_stored")).args(["--port", "0"]).arg(&path).output().unwrap();
        assert!(String::from_utf8_lossy(&second.stderr).contains("open already"));
        drop(server); // kill -9
        assert_eq!(Server::start(&path).cli(&["GET", "a"]), "\"still here\"");
    })
}

#[test]
fn scan_all() {
    within(300, || {
        let server = Server::new("scan_all");
        let mut stream = server.connect();
        let mut load = Vec::new();
        (0..10_000).for_each(|n| load.extend(request(&[b"SET", format!("old {n}").as_bytes(), b"x"])));
        ask(&mut stream, &load, &b"+OK\r\n".repeat(10_000));
        thread::scope(|s| {
            let others = s.spawn(|| {
                for n in 0..300 {
                    server.cli(&["SET", &format!("new {n}"), "x"]);
                }
            });
            while !others.is_finished() {
                let port = server.port.to_string();
                let out = Command::new("redis-cli").args(["-p", &port, "--scan"]).output().unwrap();
                let text = String::from_utf8(out.stdout).unwrap();
                let old: Vec<_> = text.lines().filter(|l| l.starts_with("old")).collect();
                assert_eq!((old.len(), old.iter().collect::<BTreeSet<_>>().len()), (10_000, 10_000));
            }
        });
    })
}

#[test]
fn all_or_none_in_exec() {
    within(300, || {
        let server = Server::new("all_or_none_in_exec");
        let mut s = server.connect();
        let q = |parts: &[&str]| request(&parts.iter().map(|p| p.as_bytes()).collect::<Vec<_>>());
        ask(&mut s, &q(&["MULTI"]), b"+OK\r\n");
        ask(&mut s, &q(&["SET", "a", "1"]), b"+QUEUED\r\n");
        ask(&mut s, &q(&["INCR", "a"]), b"+QUEUED\r\n");
        ask(&mut s, &q(&["GET", "a"]), b"+QUEUED\r\n");
        assert_eq!(server.cli(&["GET", "a"]), "(nil)", "nothing has happened yet");
        ask(&mut s, &q(&["EXEC"]), b"*3\r\n+OK\r\n:2\r\n$1\r\n2\r\n");
        // A command that nobody knows: then nothing happens at all.
        ask(&mut s, &q(&["MULTI"]), b"+OK\r\n");
        ask(&mut s, &q(&["SET", "a", "9"]), b"+QUEUED\r\n");
        ask(&mut s, &q(&["HUH"]), b"-ERR unknown command 'HUH'\r\n");
        ask(&mut s, &q(&["EXEC"]), b"-EXECABORT Transaction discarded because of previous errors.\r\n");
        ask(&mut s, &q(&["MULTI"]), b"+OK\r\n");
        ask(&mut s, &q(&["SET", "a", "9"]), b"+QUEUED\r\n");
        ask(&mut s, &q(&["DISCARD"]), b"+OK\r\n");
        ask(&mut s, &q(&["GET", "a"]), b"$1\r\n2\r\n");
        // Two counters that are always the same, and somebody who looks at both at once
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut s = server.connect();
                for n in 1..=300 {
                    let all = [q(&["MULTI"]), q(&["INCR", "x"]), q(&["INCR", "y"]), q(&["EXEC"])].concat();
                    ask(
                        &mut s,
                        &all,
                        format!("+OK\r\n+QUEUED\r\n+QUEUED\r\n*2\r\n:{n}\r\n:{n}\r\n").as_bytes(),
                    );
                }
            });
            let mut s = server.connect();
            for _ in 0..300 {
                let all =
                    [q(&["MULTI"]), q(&["EXISTS", "x"]), q(&["GET", "x"]), q(&["GET", "y"]), q(&["EXEC"])]
                        .concat();
                s.write_all(&all).unwrap();
                let mut lines = BufReader::new(&s).lines().map(Result::unwrap);
                let front: Vec<_> = lines.by_ref().take(6).collect();
                if front[5] == ":0" {
                    lines.by_ref().take(2).for_each(drop);
                    continue;
                }
                let values: Vec<_> = lines.take(4).collect();
                assert_eq!(values[1], values[3]);
            }
        });
    })
}

#[test]
fn half_a_command() {
    within(300, || {
        let server = Server::new("half_a_command");
        let mut slow = server.connect();
        let question = request(&[b"SET", b"slow", b"but sure"]);
        slow.write_all(&question[..17]).unwrap();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(server.cli(&["SET", "a", "1"]), "OK", "nobody waits for that one");
        for byte in &question[17..question.len() - 1] {
            slow.write_all(&[*byte]).unwrap();
        }
        ask(&mut slow, b"\n", b"+OK\r\n");
        assert_eq!(server.cli(&["GET", "slow"]), "\"but sure\"");
    })
}

fn memory(server: &Server) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{}/status", server.child.id())).unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1024
}

#[test]
fn announces_a_terabyte() {
    within(300, || {
        let server = Server::new("announces_a_terabyte");
        for start in ["*2\r\n$1099511627776\r\n", "*1000000000\r\n", "*1000\r\n$17825792\r\n"] {
            let mut clients: Vec<_> = (0..50).map(|_| server.connect()).collect();
            clients.iter_mut().for_each(|c| c.write_all(start.as_bytes()).unwrap());
            assert_eq!(server.cli(&["PING"]), "PONG");
        }
        assert!(memory(&server) < 200, "{} MiB", memory(&server));
        let mut s = server.connect();
        ask(&mut s, b"hello?\r\n", b"-ERR Protocol error: this isn't Redis's language\r\n");
        assert_eq!(s.read(&mut [0]).unwrap(), 0, "and it hangs up");
    })
}

#[test]
fn goes_away_while_writing() {
    within(300, || {
        let server = Server::new("goes_away_while_writing");
        for n in 0..200u32 {
            let mut s = server.connect();
            let mut all = Vec::new();
            (0..20).for_each(|_| all.extend(request(&[b"INCR", b"n"])));
            s.write_all(&all[..all.len() - n as usize % 30]).unwrap();
        } // all of them are gone without having read anything
        assert_eq!(server.cli(&["PING"]), "PONG");
        let n: u32 = server.cli(&["INCR", "n"]).strip_prefix("(integer) ").unwrap().parse().unwrap();
        assert!((1..=4001).contains(&n));
    })
}

#[test]
fn many_clients() {
    within(300, || {
        let server = Server::new("many_clients");
        thread::scope(|s| {
            for _ in 0..100 {
                s.spawn(|| {
                    let mut stream = BufReader::new(server.connect());
                    let mut before = 0;
                    for _ in 0..50 {
                        stream.get_mut().write_all(&request(&[b"INCR", b"n"])).unwrap();
                        let mut line = String::new();
                        stream.read_line(&mut line).unwrap();
                        let n: i64 = line.trim().strip_prefix(':').unwrap().parse().unwrap();
                        assert!(n > before);
                        before = n;
                    }
                });
            }
        });
        assert_eq!(server.cli(&["GET", "n"]), "\"5000\"");
    })
}

#[test]
fn many_commands_at_once() {
    within(300, || {
        let server = Server::new("many_commands_at_once");
        let mut s = server.connect();
        let (mut questions, mut answers) = (Vec::new(), Vec::new());
        for n in 1..=3000 {
            questions.extend(request(&[b"INCR", b"n"]));
            answers.extend(format!(":{n}\r\n").as_bytes());
            if n % 7 == 0 {
                questions.extend(request(&[b"GET", b"n"]));
                let text = n.to_string();
                answers.extend(format!("${}\r\n{text}\r\n", text.len()).as_bytes());
            }
        }
        ask(&mut s, &questions, &answers);
        // And large answers: more than what's sent at once
        let value = vec![b'v'; 3 << 20];
        ask(&mut s, &request(&[b"SET", b"large", &value]), b"+OK\r\n");
        let one = [format!("${}\r\n", value.len()).as_bytes(), &value, b"\r\n"].concat();
        s.write_all(&request(&[b"GET", b"large"]).repeat(20)).unwrap();
        let mut space = vec![0; one.len()];
        for _ in 0..20 {
            s.read_exact(&mut space).unwrap();
            assert!(space == one);
        }
    })
}

#[test]
fn too_much_in_multi() {
    within(300, || {
        let server = Server::new("too_much_in_multi");
        let mut s = server.connect();
        let value = vec![b'v'; 15 << 20];
        let set = |key: &str| request(&[b"SET", key.as_bytes(), &value]);
        ask(&mut s, &request(&[b"MULTI"]), b"+OK\r\n");
        (0..4).for_each(|n| ask(&mut s, &set(&format!("{n}")), b"+QUEUED\r\n"));
        for n in 4..20 {
            ask(&mut s, &set(&format!("{n}")), b"-ERR too much in MULTI\r\n");
        }
        ask(
            &mut s,
            &request(&[b"EXEC"]),
            b"-EXECABORT Transaction discarded because of previous errors.\r\n",
        );
        assert!(memory(&server) < 250, "{} MiB", memory(&server));
        // Answers that are too long: then nothing happens at all. Otherwise, somebody hears "error" for something that was done.
        ask(&mut s, &set("large"), b"+OK\r\n");
        ask(&mut s, &request(&[b"MULTI"]), b"+OK\r\n");
        ask(&mut s, &request(&[b"SET", b"first", b"1"]), b"+QUEUED\r\n");
        (0..6).for_each(|_| ask(&mut s, &request(&[b"GET", b"large"]), b"+QUEUED\r\n"));
        ask(&mut s, &request(&[b"SET", b"last", b"1"]), b"+QUEUED\r\n");
        ask(&mut s, &request(&[b"EXEC"]), b"-ERR the answers are too long, so nothing was changed\r\n");
        assert_eq!(server.cli(&["EXISTS", "first", "last", "large"]), "(integer) 1");
    })
}
