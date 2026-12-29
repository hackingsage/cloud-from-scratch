//! `hyper` on our runtime, on our TCP, on our virtual card. Inside of ./net-shell:
//!
//!     cargo run --release --example hyper_on_net &
//!     curl http://10.7.0.2/          ping 10.7.0.2

mod io;
mod server;

fn main() -> std::io::Result<()> {
    runtime::block_on(async {
        let stack = net::Stack::open("cloud0", "10.7.0.2/24")?;
        println!("listening on http://10.7.0.2/");
        server::serve(stack.listen(80)?).await
    })
}
