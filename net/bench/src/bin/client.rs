//! Linux's side:  client download SECONDS MOST_BYTES | question SECONDS | connect SECONDS
//!
//! Prints MiB per second, or the median and the slowest 1% in microseconds.
use bench::{PERIOD, QUESTION, download, pattern};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn open() -> TcpStream {
    let stream = TcpStream::connect("10.7.0.2:80").unwrap();
    stream.set_nodelay(true).unwrap();
    stream
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let time = Duration::from_secs_f64(args[2].parse().unwrap());
    let times = match args[1].as_str() {
        "download" => {
            let most: u64 = args[3].parse().unwrap();
            let (mut stream, mut space, pattern, mut at) = (open(), vec![0; 1 << 17], pattern(), 0u64);
            stream.write_all(&download(most)).unwrap();
            let start = Instant::now();
            while start.elapsed() < time {
                let n = stream.read(&mut space).unwrap();
                if n == 0 {
                    assert_eq!(at, most, "the end came too early");
                    break;
                }
                assert!(space[..n] == pattern[at as usize % PERIOD..][..n], "wrong bytes behind {at}");
                at += n as u64;
            }
            println!("{:.3}", at as f64 / (1 << 20) as f64 / start.elapsed().as_secs_f64());
            return;
        }
        "question" => {
            let (mut stream, mut answer, mut number) = (open(), [0; QUESTION], 0u64);
            repeat(time, || {
                number += 1;
                let mut question = [b'e'; QUESTION];
                question[1..9].copy_from_slice(&number.to_be_bytes());
                stream.write_all(&question).unwrap();
                stream.read_exact(&mut answer).unwrap();
                assert_eq!(answer, question);
            })
        }
        "connect" => repeat(time, || {
            let mut stream = open();
            stream.write_all(&download(1)).unwrap();
            let mut answer = Vec::new();
            stream.read_to_end(&mut answer).unwrap();
            assert_eq!(answer, [0]);
        }),
        other => panic!("{other}?"),
    };
    let at = |part: f64| times[(times.len() as f64 * part) as usize].as_secs_f64() * 1e6;
    println!("{:.1} {:.1}", at(0.5), at(0.99));
}

fn repeat(time: Duration, mut f: impl FnMut()) -> Vec<Duration> {
    let (start, mut times) = (Instant::now(), Vec::new());
    while start.elapsed() < time {
        let before = Instant::now();
        f();
        times.push(before.elapsed());
    }
    times.sort();
    times
}
