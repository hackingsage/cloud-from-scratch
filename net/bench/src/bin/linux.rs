//! Linux's own TCP: listens on 10.7.0.2:80, a thread for each connection.
use bench::{PERIOD, QUESTION, pattern, wanted};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

fn serve(mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let (mut question, pattern) = ([0; QUESTION], pattern());
    loop {
        stream.read_exact(&mut question)?;
        let Some(count) = wanted(&question) else {
            stream.write_all(&question)?;
            continue;
        };
        let mut at = 0;
        while at < count {
            let part = &pattern[at as usize % PERIOD..][..(count - at).min(1 << 16) as usize];
            stream.write_all(part)?;
            at += part.len() as u64;
        }
        return Ok(());
    }
}

fn main() {
    for stream in TcpListener::bind("10.7.0.2:80").unwrap().incoming().flatten() {
        std::thread::spawn(move || drop(serve(stream)));
    }
}
