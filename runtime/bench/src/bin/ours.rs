//! On our runtime:  ours echo|hyper|simple|costs THREADS
use hyper::{Response, server::conn::http1, service::service_fn};
use runtime::net::{TcpListener, TcpStream};
use runtime::{Builder, channel, spawn};
use std::convert::Infallible;
use std::time::Instant;

#[allow(dead_code)]
#[path = "../../../examples/hyper_server/io.rs"]
mod io;

async fn echo(stream: TcpStream) -> std::io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        match stream.read(&mut buffer).await? {
            0 => return Ok(()),
            n => stream.write_all(&buffer[..n]).await?,
        }
    }
}

async fn serve(http: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    println!("{}", listener.local_addr().unwrap().port());
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        stream.set_nodelay(true).unwrap();
        if http {
            let hello = service_fn(|_| async { Ok::<_, Infallible>(Response::new("Hello!".to_string())) });
            spawn(async move { http1::Builder::new().serve_connection(io::Io(stream), hello).await });
        } else {
            spawn(echo(stream));
        }
    }
}

fn simple() {
    use runtime::simple::{Listener, Stream, block_on, spawn};
    async fn echo(stream: Stream) -> std::io::Result<()> {
        let mut buffer = [0; 4096];
        loop {
            match stream.read(&mut buffer).await? {
                0 => return Ok(()),
                n => stream.write_all(&buffer[..n]).await?,
            }
        }
    }
    block_on(async {
        let listener = Listener::bind("127.0.0.1:0").unwrap();
        println!("{}", listener.address().unwrap().port());
        loop {
            let stream = listener.accept().await.unwrap();
            spawn(async move { drop(echo(stream).await) });
        }
    })
}

/// The same as in tokio.rs.
async fn costs() {
    let start = Instant::now();
    spawn(async {
        for _ in 0..1_000_000 {
            spawn(async {}).await.unwrap();
        }
    })
    .await
    .unwrap();
    println!("spawn_and_wait {}", start.elapsed().as_nanos() / 1_000_000);

    let start = Instant::now();
    spawn(async {
        let all: Vec<_> = (0..1_000_000).map(|_| spawn(async {})).collect();
        for one in all {
            one.await.unwrap();
        }
    })
    .await
    .unwrap();
    println!("spawn_many {}", start.elapsed().as_nanos() / 1_000_000);

    let (there, mut from_here) = channel(1);
    let (back, mut from_there) = channel(1);
    let start = Instant::now();
    let other = spawn(async move {
        while let Some(n) = from_here.recv().await {
            back.send(n + 1).await.unwrap();
        }
    });
    spawn(async move {
        for n in 0..500_000u64 {
            there.send(n).await.unwrap();
            assert_eq!(from_there.recv().await, Some(n + 1));
        }
    })
    .await
    .unwrap();
    other.await.unwrap();
    println!("there_and_back {}", start.elapsed().as_nanos() / 500_000);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let builder = Builder::new().threads(args[2].parse().unwrap());
    match args[1].as_str() {
        "echo" => builder.block_on(serve(false)),
        "hyper" => builder.block_on(serve(true)),
        "costs" => builder.block_on(costs()),
        "simple" => simple(),
        other => panic!("{other}?"),
    }
}
