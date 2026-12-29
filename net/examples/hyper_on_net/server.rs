//! A small web server on our own TCP: `/`, and `/bytes/N` with N bytes that look random but aren't.

use super::io::Io;
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode, server::conn::http1};
use net::TcpListener;
use runtime::spawn;
use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

pub async fn serve(listener: TcpListener) -> std::io::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        spawn(async move {
            let _ = stream.set_nodelay(true);
            let answer = service_fn(|request| async move { Ok::<_, Infallible>(answer(&request)) });
            // An error here is about this connection only, for example because the other side hung up.
            let _ = http1::Builder::new().serve_connection(Io(stream), answer).await;
        });
    }
}

fn answer(request: &Request<Incoming>) -> Response<Content> {
    let path = request.uri().path();
    if path == "/" {
        return Response::new(Content::Text(Some("Hello from a TCP made by hand.\n")));
    }
    match path.strip_prefix("/bytes/").and_then(|n| n.parse().ok()) {
        Some(count) => Response::new(Content::Bytes { at: 0, count }),
        None => {
            let mut response = Response::new(Content::Text(Some("There's nothing here.\n")));
            *response.status_mut() = StatusCode::NOT_FOUND;
            response
        }
    }
}

pub enum Content {
    Text(Option<&'static str>),
    Bytes { at: u64, count: u64 },
}

/// The byte at this place. The same for everybody, so that a client can check it.
pub fn byte(at: u64) -> u8 {
    (at.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8
}

impl Body for Content {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Poll::Ready(match &mut *self {
            Content::Text(text) => text.take().map(|t| Ok(Frame::data(Bytes::from_static(t.as_bytes())))),
            Content::Bytes { at, count } if *at < *count => {
                let end = (*at + 65536).min(*count);
                let part: Vec<u8> = (*at..end).map(byte).collect();
                *at = end;
                Some(Ok(Frame::data(part.into())))
            }
            Content::Bytes { .. } => None,
        })
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(match self {
            Content::Text(text) => text.map_or(0, |t| t.len() as u64),
            Content::Bytes { at, count } => count - at,
        })
    }
}
