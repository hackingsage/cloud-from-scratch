//! Sends back whatever it gets:  cargo run --release --example echo, and then:  nc 127.0.0.1 8080
use runtime::net::{TcpListener, TcpStream};
use runtime::{block_on, sleep, spawn};
use std::time::Duration;

async fn serve(stream: TcpStream) -> std::io::Result<()> {
    let mut buffer = [0; 4096];
    loop {
        let n = stream.read(&mut buffer).await?;
        if n == 0 {
            return Ok(());
        }
        stream.write_all(&buffer[..n]).await?;
    }
}

fn main() -> std::io::Result<()> {
    block_on(async {
        let listener = TcpListener::bind("127.0.0.1:8080")?;
        println!("listening on {}", listener.local_addr()?);
        loop {
            match listener.accept().await {
                Ok((stream, from)) => drop(spawn(async move {
                    if let Err(e) = serve(stream).await {
                        eprintln!("{from}: {e}");
                    }
                })),
                Err(e) => {
                    // Probably too many open files. The next try would fail as well, so give others time to end.
                    eprintln!("can't accept: {e}");
                    sleep(Duration::from_millis(100)).await;
                }
            }
        }
    })
}
