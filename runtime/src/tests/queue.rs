use crate::queue::{queue, queue_at};
use std::sync::Arc;

fn never(_: usize) {
    panic!("there was space");
}

#[test]
fn first_in_first_out() {
    let (mut local, stealer) = queue();
    assert!(stealer.is_empty());
    (0..256).for_each(|i| local.push(i, &mut never));
    assert!(!stealer.is_empty());
    assert!((0..256).all(|i| local.pop() == Some(i)));
    assert_eq!(local.pop(), None);
}

#[test]
fn full_ring_overflows() {
    let (mut local, _) = queue();
    (0..256).for_each(|i| local.push(i, &mut never));
    let mut out = Vec::new();
    local.push(256, &mut |i| out.push(i));
    assert_eq!(out, (0..128).chain([256]).collect::<Vec<_>>());
    let rest: Vec<_> = std::iter::from_fn(|| local.pop()).collect();
    assert_eq!(rest, (128..256).collect::<Vec<_>>());
}

#[test]
fn positions_run_over() {
    let (mut local, stealer) = queue_at(u32::MAX - 100);
    let (mut thief, _) = queue_at(u32::MAX - 3);
    let mut out = Vec::new();
    for i in 0..1000 {
        local.push(i, &mut never);
        if i % 3 == 0 {
            out.extend(local.pop());
        }
        if i % 50 == 0 {
            out.extend(stealer.steal_into(&mut thief));
            out.extend(std::iter::from_fn(|| thief.pop()));
        }
    }
    out.extend(std::iter::from_fn(|| local.pop()));
    out.sort();
    assert_eq!(out, (0..1000).collect::<Vec<_>>());
}

#[test]
fn steals_half() {
    let (mut local, stealer) = queue();
    let (mut thief, _) = queue();
    assert_eq!(stealer.steal_into(&mut thief), None);
    (0..9).for_each(|i| local.push(i, &mut never));
    assert_eq!(stealer.steal_into(&mut thief), Some(4));
    assert_eq!(std::iter::from_fn(|| thief.pop()).collect::<Vec<_>>(), [0, 1, 2, 3]);
    assert_eq!(std::iter::from_fn(|| local.pop()).collect::<Vec<_>>(), [5, 6, 7, 8]);
}

#[test]
fn what_is_left_is_dropped() {
    let item = Arc::new(());
    let (mut local, _stealer) = queue();
    (0..10).for_each(|_| local.push(item.clone(), &mut |_| {}));
    drop(local);
    assert_eq!(Arc::strong_count(&item), 1);
}

#[test]
fn many_thieves() {
    let count = if cfg!(miri) { 2_000 } else { 1_000_000 };
    let (mut local, stealer) = queue();
    let stealer = Arc::new(stealer);
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let thieves: Vec<_> = (0..4)
        .map(|_| {
            let (stealer, over) = (stealer.clone(), over.clone());
            std::thread::spawn(move || {
                let (mut own, _) = queue();
                let mut got = Vec::new();
                while !over.load(std::sync::atomic::Ordering::Acquire) || !stealer.is_empty() {
                    got.extend(stealer.steal_into(&mut own));
                    got.extend(std::iter::from_fn(|| own.pop()));
                    std::thread::yield_now();
                }
                got
            })
        })
        .collect();
    let mut all = Vec::new();
    for i in 0..count {
        local.push(i, &mut |i| all.push(i));
        if i % 5 == 0 {
            all.extend(local.pop());
        }
    }
    all.extend(std::iter::from_fn(|| local.pop()));
    over.store(true, std::sync::atomic::Ordering::Release);
    thieves.into_iter().for_each(|t| all.extend(t.join().unwrap()));
    all.sort();
    assert!(all.iter().copied().eq(0..count), "{} instead of {count}", all.len());
}
