//! smoltcp behind the card cloud0, as 10.7.0.2:80. Buffers and congestion control are like ours.
use bench::{PERIOD, QUESTION, pattern, wanted};
use smoltcp::iface::{Config, Interface, SocketSet};
use smoltcp::phy::{Medium, TunTapInterface, wait};
use smoltcp::socket::tcp;
use smoltcp::time::{Duration, Instant};
use smoltcp::wire::{EthernetAddress, IpAddress, IpCidr};
use std::os::fd::AsRawFd;

#[derive(Default, Clone)]
struct Answer {
    question: Vec<u8>,
    /// How many are sent, and how many are wanted
    download: Option<(u64, u64)>,
}

fn main() {
    let mut card = TunTapInterface::new("cloud0", Medium::Ethernet).unwrap();
    let fd = card.as_raw_fd();
    let mut config = Config::new(EthernetAddress([2, 0, 0, 0, 0, 2]).into());
    config.random_seed = 5;
    let mut iface = Interface::new(config, &mut card, Instant::now());
    iface.update_ip_addrs(|a| a.push(IpCidr::new(IpAddress::v4(10, 7, 0, 2), 24)).unwrap());
    let mut sockets = SocketSet::new(vec![]);
    let handles: Vec<_> = (0..64)
        .map(|_| {
            let buffer = || tcp::SocketBuffer::new(vec![0; 256 * 1024]);
            let mut socket = tcp::Socket::new(buffer(), buffer());
            socket.set_nagle_enabled(false);
            socket.set_congestion_control(tcp::CongestionControl::Reno);
            sockets.add(socket)
        })
        .collect();
    let mut answers = vec![Answer::default(); handles.len()];
    let pattern = pattern();
    loop {
        iface.poll(Instant::now(), &mut card, &mut sockets);
        let mut busy = false;
        for (handle, answer) in handles.iter().zip(&mut answers) {
            let socket = sockets.get_mut::<tcp::Socket>(*handle);
            if !socket.is_open() {
                *answer = Answer::default();
                socket.listen(80).unwrap();
            }
            if answer.download.is_none() && socket.can_recv() {
                let missing = QUESTION - answer.question.len();
                let part =
                    socket.recv(|b| (b.len().min(missing), b[..b.len().min(missing)].to_vec())).unwrap();
                answer.question.extend(part);
                if answer.question.len() == QUESTION {
                    match wanted(&answer.question) {
                        Some(count) => answer.download = Some((0, count)),
                        None => assert_eq!(socket.send_slice(&answer.question), Ok(QUESTION)),
                    }
                    answer.question.clear();
                    busy = true;
                }
            }
            if let Some((at, count)) = &mut answer.download {
                while at < count && socket.can_send() {
                    let part = &pattern[*at as usize % PERIOD..][..(*count - *at).min(1 << 16) as usize];
                    *at += socket.send_slice(part).unwrap() as u64;
                    busy = true;
                }
                if at == count {
                    socket.close();
                }
            } else if !socket.may_recv() && socket.may_send() {
                socket.close(); // they've said goodbye
            }
        }
        if !busy {
            let time = iface.poll_delay(Instant::now(), &sockets).unwrap_or(Duration::from_millis(100));
            wait(fd, Some(time)).unwrap();
        }
    }
}
