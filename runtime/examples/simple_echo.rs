//! Sends back whatever it gets, on one thread:  cargo run --example simple_echo, and then:  nc 127.0.0.1 8080
use runtime::simple::{Listener, Stream, block_on, spawn};

async fn serve(stream: Stream) -> std::io::Result<()> {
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
        let listener = Listener::bind("127.0.0.1:8080")?;
        println!("listening on {}", listener.address()?);
        loop {
            let stream = listener.accept().await?;
            spawn(async move {
                if let Err(e) = serve(stream).await {
                    eprintln!("a connection ended: {e}");
                }
            });
        }
    })
}
