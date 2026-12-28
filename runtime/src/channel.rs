//! Sends values from any number of tasks to one, and makes the senders wait if it can't keep up.

use crate::sync::{Mutex, lock, wake};
use crate::turns::{give_back, poll_budget};
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker, ready};

struct Channel<T> {
    items: VecDeque<T>,
    places: usize,
    receiver: Option<Waker>,
    receiver_gone: bool,
    senders: usize,
    /// Those who wait for a free place, in order. Whoever is woken is taken out first.
    line: VecDeque<(u64, Waker)>,
    next: u64,
}

pub struct Sender<T>(Arc<Mutex<Channel<T>>>);
pub struct Receiver<T>(Arc<Mutex<Channel<T>>>);

/// The receiver is gone. Here's your value back.
#[derive(Debug, PartialEq, Eq)]
pub struct Closed<T>(pub T);

/// A channel with this many places. If they're all taken, `send` waits.
pub fn channel<T>(places: usize) -> (Sender<T>, Receiver<T>) {
    assert!(places > 0, "a channel needs at least one place");
    let channel = Arc::new(Mutex::new(Channel {
        items: VecDeque::new(),
        places,
        receiver: None,
        receiver_gone: false,
        senders: 1,
        line: VecDeque::new(),
        next: 0,
    }));
    (Sender(channel.clone()), Receiver(channel))
}

impl<T> Channel<T> {
    /// There's a free place. Who's next?
    fn next_in_line(&mut self) -> Option<Waker> {
        if self.items.len() < self.places { self.line.pop_front().map(|(_, waker)| waker) } else { None }
    }

    /// Whoever takes a waker out of the line must drop it after the lock: that may run somebody's code.
    fn leave_line(&mut self, name: u64) -> Option<Waker> {
        let at = self.line.iter().position(|(n, _)| *n == name)?;
        self.line.remove(at).map(|(_, waker)| waker)
    }
}

struct Send<'a, T> {
    channel: &'a Mutex<Channel<T>>,
    value: Option<T>,
    /// Our name in the line, once we've been there.
    name: Option<u64>,
}

impl<T> Unpin for Send<'_, T> {}

impl<T> Future for Send<'_, T> {
    type Output = Result<(), Closed<T>>;

    // ANCHOR: send
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output> {
        ready!(poll_budget(cx));
        let this = &mut *self;
        let _old; // dropped after the lock
        let mut channel = lock(this.channel);
        if channel.receiver_gone {
            return Poll::Ready(Err(Closed(this.value.take().expect("it isn't done"))));
        }
        if channel.items.len() < channel.places {
            channel.items.extend(this.value.take());
            _old = this.name.and_then(|name| channel.leave_line(name));
            let receiver = channel.receiver.take();
            drop(channel);
            receiver.into_iter().for_each(wake);
            return Poll::Ready(Ok(()));
        }
        let waker = cx.waker().clone();
        match this.name {
            Some(name) => match channel.line.iter_mut().find(|(n, _)| *n == name) {
                Some((_, place)) => _old = Some(std::mem::replace(place, waker)),
                // We were woken, but somebody else was faster. We were the first, and stay it.
                None => channel.line.push_front((name, waker)),
            },
            None => {
                let name = channel.next;
                channel.next += 1;
                this.name = Some(name);
                channel.line.push_back((name, waker));
            }
        }
        give_back();
        Poll::Pending
    }
    // ANCHOR_END: send
}

// ANCHOR: drop
impl<T> Drop for Send<'_, T> {
    fn drop(&mut self) {
        // Done, or never in the line? Then there's nothing to give back.
        let (Some(_), Some(name)) = (&self.value, self.name) else { return };
        let mut channel = lock(self.channel);
        let own = channel.leave_line(name);
        // If we aren't in the line any more, we've been woken for a free place. We won't use it, so the next one gets it.
        let next = if own.is_none() { channel.next_in_line() } else { None };
        drop(channel);
        drop(own);
        next.into_iter().for_each(wake);
    }
}
// ANCHOR_END: drop

impl<T> Sender<T> {
    /// Waits for a free place. If this future is dropped before it's done, the value is gone and wasn't sent.
    pub async fn send(&self, value: T) -> Result<(), Closed<T>> {
        Send { channel: &self.0, value: Some(value), name: None }.await
    }
}

impl<T> Receiver<T> {
    /// The next value, or `None` if there will never be one. If this future is dropped, no value is lost.
    pub async fn recv(&mut self) -> Option<T> {
        std::future::poll_fn(|cx| self.poll_recv(cx)).await
    }

    pub fn poll_recv(&mut self, cx: &mut Context) -> Poll<Option<T>> {
        ready!(poll_budget(cx));
        let mut channel = lock(&self.0);
        if let Some(item) = channel.items.pop_front() {
            let next = channel.next_in_line();
            drop(channel);
            next.into_iter().for_each(wake);
            return Poll::Ready(Some(item));
        }
        if channel.senders == 0 {
            return Poll::Ready(None);
        }
        let old = channel.receiver.replace(cx.waker().clone());
        drop(channel);
        drop(old);
        give_back();
        Poll::Pending
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Sender<T> {
        lock(&self.0).senders += 1;
        Sender(self.0.clone())
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut channel = lock(&self.0);
        channel.senders -= 1;
        let last = if channel.senders == 0 { channel.receiver.take() } else { None };
        drop(channel);
        last.into_iter().for_each(wake);
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut channel = lock(&self.0);
        channel.receiver_gone = true;
        let rest = (std::mem::take(&mut channel.items), channel.receiver.take());
        let line = std::mem::take(&mut channel.line);
        drop(channel);
        line.into_iter().for_each(|(_, waker)| wake(waker));
        drop(rest);
    }
}
