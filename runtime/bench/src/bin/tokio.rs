//! The same on Tokio:  tokio echo|hyper|costs THREADS
use hyper::rt::{Read, ReadBufCursor, Write};
use hyper::{Response, server::conn::http1, service::service_fn};
use std::convert::Infallible;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::spawn;
use tokio::sync::mpsc::channel;

async fn echo(mut stream: TcpStream) -> io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        match stream.read(&mut buffer).await? {
            0 => return Ok(()),
            n => stream.write_all(&buffer[..n]).await?,
        }
    }
}

struct Io(TcpStream);

impl Read for Io {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        mut buffer: ReadBufCursor,
    ) -> Poll<io::Result<()>> {
        let mut space = ReadBuf::new(buffer.initialize_unfilled());
        ready!(Pin::new(&mut self.0).poll_read(cx, &mut space))?;
        let n = space.filled().len();
        // SAFETY: that many bytes were filled.
        unsafe { buffer.advance(n) };
        Poll::Ready(Ok(()))
    }
}

impl Write for Io {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context, data: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, data)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        parts: &[io::IoSlice],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write_vectored(cx, parts)
    }
}

async fn serve(http: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("{}", listener.local_addr().unwrap().port());
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        stream.set_nodelay(true).unwrap();
        if http {
            let hello = service_fn(|_| async { Ok::<_, Infallible>(Response::new("Hello!".to_string())) });
            spawn(async move { http1::Builder::new().serve_connection(Io(stream), hello).await });
        } else {
            spawn(echo(stream));
        }
    }
}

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
    let threads = args[2].parse().unwrap();
    let runtime =
        tokio::runtime::Builder::new_multi_thread().worker_threads(threads).enable_all().build().unwrap();
    match args[1].as_str() {
        "echo" => runtime.block_on(serve(false)),
        "hyper" => runtime.block_on(serve(true)),
        "costs" => runtime.block_on(costs()),
        other => panic!("{other}?"),
    }
}
