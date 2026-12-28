//! A small web server: `/`, `/slow`, `/panic`, and the files of one folder under `/file/`.

use super::io::{Clock, Io};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode, server::conn::http1};
use runtime::{JoinHandle, net::TcpListener, sleep, spawn, unblock};
use std::convert::Infallible;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

// ANCHOR: serve
pub async fn serve(listener: TcpListener, folder: PathBuf, patience: Duration) {
    let folder = Arc::new(folder);
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            // Probably too many open files. The next try would fail as well, so give others time to end.
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let folder = folder.clone();
        spawn(async move {
            let _ = stream.set_nodelay(true);
            let answer = service_fn(move |request| {
                let folder = folder.clone();
                async move { Ok::<_, Infallible>(answer(request, &folder).await) }
            });
            let mut http = http1::Builder::new();
            http.timer(Clock).header_read_timeout(patience);
            // An error here is about this connection only, for example because the other side hung up.
            let _ = http.serve_connection(Io(stream), answer).await;
        });
    }
}
// ANCHOR_END: serve

async fn answer(request: Request<Incoming>, folder: &Path) -> Response<Content> {
    match request.uri().path() {
        "/" => text(StatusCode::OK, "Hello from a runtime made by hand.\n"),
        "/slow" => {
            sleep(Duration::from_secs(1)).await;
            text(StatusCode::OK, "That was one second.\n")
        }
        "/panic" => panic!("somebody asked for it"),
        path => match path.strip_prefix("/file/") {
            Some(name) => match open(folder, name).await {
                Some(content) => Response::new(content),
                None => text(StatusCode::NOT_FOUND, "There's no such file.\n"),
            },
            None => text(StatusCode::NOT_FOUND, "There's nothing here.\n"),
        },
    }
}

fn text(status: StatusCode, text: &'static str) -> Response<Content> {
    let mut response = Response::new(Content::Text(Some(Bytes::from_static(text.as_bytes()))));
    *response.status_mut() = status;
    response
}

/// Only files that lie directly in the folder.
async fn open(folder: &Path, name: &str) -> Option<Content> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']) {
        return None;
    }
    let path = folder.join(name);
    let open = move || {
        // Not a folder, and not something that blocks when it's opened
        if !std::fs::metadata(&path).ok()?.is_file() {
            return None;
        }
        let file = File::open(&path).ok()?;
        let length = file.metadata().ok()?.len();
        Some((file, length))
    };
    let (file, left) = unblock(open).await.ok()??;
    Some(Content::File { left, next: read(file, left) })
}

type Part = JoinHandle<io::Result<(File, Vec<u8>)>>;

/// Reads the next part, on a thread that may block.
fn read(mut file: File, left: u64) -> Part {
    unblock(move || {
        let mut part = vec![0; left.min(256 * 1024) as usize];
        file.read_exact(&mut part)?; // an error if somebody has made the file shorter meanwhile
        Ok((file, part))
    })
}

pub enum Content {
    Text(Option<Bytes>),
    File { left: u64, next: Part },
}

impl Body for Content {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        match &mut *self {
            Content::Text(text) => Poll::Ready(text.take().map(|t| Ok(Frame::data(t)))),
            Content::File { left: 0, .. } => Poll::Ready(None),
            Content::File { left, next } => {
                let read_part =
                    ready!(Pin::new(&mut *next).poll(cx)).map_err(|e| io::Error::other(e.to_string()));
                let (file, part) = match read_part.flatten() {
                    Ok(done) => done,
                    Err(e) => return Poll::Ready(Some(Err(e))),
                };
                *left -= part.len() as u64;
                if *left > 0 {
                    *next = read(file, *left);
                }
                Poll::Ready(Some(Ok(Frame::data(part.into()))))
            }
        }
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(match self {
            Content::Text(text) => text.as_ref().map_or(0, |t| t.len() as u64),
            Content::File { left, .. } => *left,
        })
    }
}
