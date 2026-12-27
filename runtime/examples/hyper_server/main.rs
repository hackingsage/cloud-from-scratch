//! `hyper`, an HTTP library that many Rust servers use, on our runtime:
//!
//!     cargo run --release --example hyper_server -- FOLDER [PORT]
//!     curl http://127.0.0.1:8080/

mod io;
mod server;

use std::time::Duration;

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().unwrap_or_else(|| ".".into());
    let port: u16 = args.next().map_or(Ok(8080), |p| p.parse()).map_err(std::io::Error::other)?;
    runtime::block_on(async {
        let listener = runtime::net::TcpListener::bind(("127.0.0.1", port))?;
        println!("listening on http://{}/", listener.local_addr()?);
        server::serve(listener, folder.into(), Duration::from_secs(30)).await;
        Ok(())
    })
}
