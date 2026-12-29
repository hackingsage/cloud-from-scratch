//! ours [simple]: behind the card cloud0, as 10.7.0.2:80
use bench::{PERIOD, QUESTION, pattern, wanted};
use net::{Stack, TcpStream, card::Card, simple};

async fn serve(stream: TcpStream) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let (mut question, mut filled, pattern) = ([0; QUESTION], 0, pattern());
    loop {
        match stream.read(&mut question[filled..]).await? {
            0 => return Ok(()),
            n => filled += n,
        }
        if filled < QUESTION {
            continue;
        }
        filled = 0;
        let Some(count) = wanted(&question) else {
            stream.write_all(&question).await?;
            continue;
        };
        let mut at = 0;
        while at < count {
            let part = &pattern[at as usize % PERIOD..][..(count - at).min(1 << 16) as usize];
            stream.write_all(part).await?;
            at += part.len() as u64;
        }
        return Ok(());
    }
}

fn main() -> std::io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("simple") {
        return simple::serve(&Card::open("cloud0")?, [10, 7, 0, 2].into(), 80, |question| {
            let count = wanted(question.get(..QUESTION)?)?;
            Some((0..count as usize).map(|i| (i % PERIOD) as u8).collect())
        });
    }
    runtime::Builder::new().threads(4).block_on(async {
        let listener = Stack::open("cloud0", "10.7.0.2/24")?.listen(80)?;
        loop {
            let (stream, _) = listener.accept().await?;
            runtime::spawn(async move { drop(serve(stream).await) });
        }
    })
}
