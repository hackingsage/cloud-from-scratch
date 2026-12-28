//! Asks as fast as it can, one question at a time on each connection:  client PORT CONNECTIONS SECONDS [http]
//!
//! Prints questions per second, and the median and the slowest 1% of the waiting times, in microseconds.
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [port, count, seconds] = [1, 2, 3].map(|i| args[i].parse::<u64>().unwrap());
    let http = args.get(4).is_some();
    // 0: only a warm-up, 1: it counts, 2: the end
    let phase = Arc::new(AtomicU32::new(0));
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    runtime.block_on(async {
        // First all connections, and then the questions. Otherwise the first ones would keep the server from accepting.
        let mut streams = Vec::new();
        for _ in 0..count {
            let stream = TcpStream::connect(("127.0.0.1", port as u16)).await.unwrap();
            stream.set_nodelay(true).unwrap();
            streams.push(stream);
        }
        let mut tasks = Vec::new();
        for (number, mut stream) in (0..count).zip(streams) {
            let phase = phase.clone();
            tasks.push(tokio::spawn(async move {
                let mut times: Vec<u32> = Vec::new();
                let mut question = [0u8; 64];
                let mut answer = vec![0u8; 64];
                let get = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n";
                if http {
                    stream.write_all(get).await.unwrap();
                    let mut space = [0; 1000];
                    let n = stream.read(&mut space).await.unwrap();
                    assert!(space[..n].ends_with(b"\r\n\r\nHello!"));
                    answer.resize(n, 0); // from now on, all have this length
                }
                for i in 0u64.. {
                    let now = phase.load(Relaxed);
                    if now == 2 {
                        break;
                    }
                    question[..8].copy_from_slice(&i.to_ne_bytes());
                    question[8..16].copy_from_slice(&number.to_ne_bytes());
                    let start = Instant::now();
                    stream.write_all(if http { get } else { &question }).await.unwrap();
                    stream.read_exact(&mut answer).await.unwrap();
                    if now == 1 {
                        times.push(start.elapsed().as_nanos() as u32);
                    }
                    assert!(
                        if http { answer.ends_with(b"Hello!") } else { answer == question },
                        "a wrong answer"
                    );
                }
                times
            }));
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
        phase.store(1, Relaxed);
        let start = Instant::now();
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        phase.store(2, Relaxed);
        let time = start.elapsed().as_secs_f64();
        let mut times = Vec::new();
        for task in tasks {
            times.extend(task.await.unwrap());
        }
        times.sort_unstable();
        let at = |part: f64| times[(times.len() as f64 * part) as usize] as f64 / 1000.0;
        println!("{:.0} {:.1} {:.1}", times.len() as f64 / time, at(0.5), at(0.99));
    });
}
