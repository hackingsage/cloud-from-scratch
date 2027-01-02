mod common;
#[path = "common/power.rs"]
mod power;

use common::{Dice, fresh, within};
use power::Power;
use std::collections::BTreeMap;
use std::fs;
use std::ops::Bound::*;
use std::time::Duration;
use store::page::PageNo;
use store::{Error, Options, Store, View, check};

type Map = BTreeMap<Vec<u8>, Vec<u8>>;

fn open(power: &Power) -> Result<Store, Error> {
    Store::open_with(power, "s", Options { cache_pages: 20, clear_at: 30, ..Options::default() })
}

/// Never clears the log by itself.
fn open_long(power: &Power) -> Store {
    Store::open_with(power, "s", Options { cache_pages: 20, clear_at: u64::MAX / 8, ..Options::default() })
        .unwrap()
}

fn content(view: &View) -> Map {
    view.range(..).collect::<Result<_, _>>().unwrap()
}

fn set(store: &Store, key: &str, value: &str) {
    let mut tx = store.write().unwrap();
    tx.set(key.as_bytes(), value.as_bytes()).unwrap();
    tx.commit().unwrap();
}

fn get(store: &Store, key: &str) -> Option<String> {
    store.read().unwrap().get(key.as_bytes()).unwrap().map(|v| String::from_utf8(v).unwrap())
}

#[test]
fn there_and_back() {
    let store = Store::open(fresh("store_there_and_back").join("s")).unwrap();
    assert!(store.read().unwrap().is_empty());
    let mut tx = store.write().unwrap();
    assert!(tx.set(b"b", b"2").unwrap() && tx.set(b"a", b"1").unwrap() && !tx.set(b"b", b"3").unwrap());
    assert_eq!((tx.len(), tx.get(b"b").unwrap()), (2, Some(b"3".to_vec())));
    assert_eq!(tx.range(..).count(), 2);
    assert_eq!(store.read().unwrap().len(), 0, "not before the commit");
    tx.commit().unwrap();
    assert_eq!(
        (get(&store, "a"), get(&store, "b"), get(&store, "c")),
        (Some("1".into()), Some("3".into()), None)
    );
    let mut tx = store.write().unwrap();
    assert!(tx.remove(b"a").unwrap() && !tx.remove(b"a").unwrap());
    tx.commit().unwrap();
    let view = store.read().unwrap();
    assert_eq!((view.len(), view.get(b"a").unwrap()), (1, None));
    let between: Vec<_> =
        view.range((Excluded(&b"a"[..]), Included(&b"b"[..]))).map(Result::unwrap).collect();
    assert_eq!(between, [(b"b".to_vec(), b"3".to_vec())]);
}

#[test]
fn opens_again() {
    let path = fresh("store_opens_again").join("s");
    for round in 0..5 {
        let store = Store::open(&path).unwrap();
        let view = store.read().unwrap();
        assert_eq!(view.len(), round * 500);
        check::store(&view).unwrap();
        for n in round * 500..(round + 1) * 500 {
            let mut tx = store.write().unwrap();
            tx.set(format!("{n}").as_bytes(), &[7; 100]).unwrap();
            tx.append().unwrap(); // the last one below waits for all
        }
        set(&store, "0", &format!("{round}"));
    }
}

#[test]
fn dropped_never_happened() {
    let power = Power::new();
    let store = open(&power).unwrap();
    set(&store, "a", "1");
    let mut tx = store.write().unwrap();
    tx.set(b"a", b"2").unwrap();
    tx.set(b"b", &[1; 50_000]).unwrap();
    drop(tx);
    assert_eq!((get(&store, "a"), get(&store, "b")), (Some("1".into()), None));
    let before = power.operations();
    store.write().unwrap().commit().unwrap();
    assert_eq!(power.operations(), before, "nothing has changed, so there's nothing to write");
    check::store(&store.read().unwrap()).unwrap();
}

#[test]
fn a_change_that_fails() {
    // What's too long changes nothing, and the transaction goes on.
    let store = open(&Power::new()).unwrap();
    let mut tx = store.write().unwrap();
    tx.set(b"a", b"1").unwrap();
    assert_eq!(tx.set(&[0; 1025], b""), Err(Error::TooLong));
    tx.commit().unwrap();
    assert_eq!(get(&store, "a"), Some("1".into()));
}

/// A store with a log of five commits, never cleared. Also the state after each of them, and how long the log was.
fn five_commits() -> (Power, Vec<(usize, Map)>) {
    let power = Power::new();
    let store = open_long(&power);
    let mut states = vec![(power.bytes("s-log").len(), Map::new())];
    for n in 0..5u8 {
        let mut tx = store.write().unwrap();
        (0..=n).for_each(|i| _ = tx.set(&[i], &vec![n; 300 * (n as usize + 1)]).unwrap());
        if n == 3 {
            tx.remove(&[1]).unwrap();
        }
        tx.commit().unwrap();
        states.push((power.bytes("s-log").len(), content(&store.read().unwrap())));
    }
    (power, states)
}

#[test]
fn log_cut_off_at_every_length() {
    let (power, states) = five_commits();
    let (tree, log) = (power.bytes("s"), power.bytes("s-log"));
    assert!(tree.is_empty(), "it was never cleared");
    // Each length would take long, and most places inside of a page are alike.
    for length in (0..=log.len()).filter(|l| (l + 4096 - 32) % 4120 < 40 || l % 97 == 0 || *l == log.len()) {
        let after = Power::new();
        after.put("s-log", log[..length].to_vec());
        after.put("s", tree.clone());
        if (1..32).contains(&length) {
            assert_eq!(
                open(&after).err(),
                Some(Error::Damaged(PageNo(0))),
                "a header is there or not, never half"
            );
            continue;
        }
        let store = open(&after).unwrap();
        let expected =
            states.iter().rfind(|(end, _)| *end <= length).map_or(Map::new(), |(_, map)| map.clone());
        let view = store.read().unwrap();
        assert_eq!(content(&view), expected, "{length} of {}", log.len());
        check::store(&view).unwrap();
    }
}

#[test]
fn commit_is_all_or_nothing() {
    // The same, with one wrong byte somewhere in the log instead of its end
    let (power, states) = five_commits();
    let log = power.bytes("s-log");
    for at in (32..log.len()).step_by(53) {
        let after = Power::new();
        let mut wrong = log.clone();
        wrong[at] ^= 0x10;
        after.put("s-log", wrong);
        after.put("s", Vec::new());
        let expected = &states.iter().rfind(|(end, _)| *end <= at).map_or(Map::new(), |(_, map)| map.clone());
        assert_eq!(&content(&open(&after).unwrap().read().unwrap()), expected, "byte {at}");
    }
}

#[test]
fn nobody_sees_what_isnt_saved() {
    let store = open(&Power::new()).unwrap();
    set(&store, "a", "1");
    let mut tx = store.write().unwrap();
    tx.set(b"a", b"2").unwrap();
    let first = tx.append().unwrap();
    assert_eq!(get(&store, "a"), Some("1".into()), "a power cut could still take it back");
    let mut tx = store.write().unwrap();
    assert_eq!(tx.get(b"a").unwrap(), Some(b"2".to_vec()), "but the next one goes on from there");
    tx.set(b"b", b"3").unwrap();
    let second = tx.append().unwrap();
    first.wait().unwrap();
    assert_eq!(
        (get(&store, "a"), get(&store, "b")),
        (Some("2".into()), Some("3".into())),
        "one wait for both"
    );
    second.wait().unwrap();
}

#[test]
fn opens_twice_in_a_row() {
    let power = Power::new();
    let store = open_long(&power);
    set(&store, "a", "1");
    drop(store);
    for n in 0..3 {
        let store = open_long(&power);
        assert_eq!(
            (get(&store, "a"), store.log_pages()),
            (Some("1".into()), 0),
            "the log is empty after opening"
        );
        set(&store, "n", &format!("{n}"));
    }
}

#[test]
fn old_entries_behind_new_ones() {
    // The log begins again, and the new entries are fewer. Behind them, there are still old ones, with right checksums.
    let power = Power::new();
    let store = open_long(&power);
    (0..50).for_each(|n| set(&store, "a", &format!("old {n}")));
    assert!(store.clear().unwrap());
    set(&store, "a", "new");
    let long = power.bytes("s-log").len();
    drop(store);
    assert!(long > 50 * 4096, "the old ones are still there");
    assert_eq!(get(&open_long(&power), "a"), Some("new".into()));
}

#[test]
fn somebody_elses_log() {
    let (one, two) = (Power::new(), Power::new());
    for (power, value) in [(&one, "one"), (&two, "two")] {
        let store = open_long(power);
        set(&store, "a", value);
        assert!(store.clear().unwrap());
        set(&store, "b", value);
    }
    let (tree, log) = (one.bytes("s"), two.bytes("s-log"));
    one.put("s-log", log.clone());
    assert_eq!(open(&one).err(), Some(Error::Damaged(PageNo(0))));
    assert!(one.bytes("s") == tree && one.bytes("s-log") == log, "and nothing was changed");
}

#[test]
fn damaged_header() {
    let power = Power::new();
    let store = open_long(&power);
    set(&store, "a", "1");
    assert!(store.clear().unwrap());
    drop(store);
    let (tree, mut log) = (power.bytes("s"), power.bytes("s-log"));
    log[20] ^= 1;
    power.put("s-log", log.clone());
    assert_eq!(open(&power).err(), Some(Error::Damaged(PageNo(0))));
    assert!(power.bytes("s") == tree && power.bytes("s-log") == log);
}

#[test]
fn log_is_missing() {
    // Was the store killed while it copied pages from the log? Then the tree's file alone is a mixture of old and new, and
    // nobody can see that. So it isn't opened.
    let power = Power::new();
    let store = open_long(&power);
    let both = |value: &str| {
        let mut tx = store.write().unwrap();
        (0..200).for_each(|n| _ = tx.set(format!("m{n:03}").as_bytes(), &[1; 100]).unwrap());
        tx.set(b"a", value.as_bytes()).unwrap();
        tx.set(b"z", value.as_bytes()).unwrap();
        tx.commit().unwrap();
    };
    both("old");
    assert!(store.clear().unwrap());
    both("new");
    power.cut_after(2);
    assert!(store.clear().is_err());
    let after = Power::new();
    after.put("s", power.bytes("s"));
    assert_eq!(open(&after).err(), Some(Error::Damaged(PageNo(0))));
    assert!(after.bytes("s") == power.bytes("s"), "and nothing was changed");
}

#[test]
fn strange_options() {
    for (clear_at, patience) in [(u64::MAX, Duration::ZERO), (0, Duration::MAX), (1, Duration::ZERO)] {
        let store =
            Store::open_with(&Power::new(), "s", Options { clear_at, patience, cache_pages: 0 }).unwrap();
        (0..50).for_each(|n| set(&store, &format!("{n}"), "x"));
        assert!(store.clear().unwrap());
        check::store(&store.read().unwrap()).unwrap();
    }
}

#[test]
fn only_the_keys() {
    let store = open(&Power::new()).unwrap();
    let mut tx = store.write().unwrap();
    (0..100u8).for_each(|n| _ = tx.set(&[n], &[n; 5000]).unwrap());
    assert!(tx.has(&[7]).unwrap() && !tx.has(&[200]).unwrap());
    assert_eq!(tx.keys(&[90][..]..).count(), 10);
    tx.commit().unwrap();
    let view = store.read().unwrap();
    assert!(view.has(&[7]).unwrap() && !view.has(&[200]).unwrap());
    let keys: Vec<_> = view.keys(&[10][..]..&[13][..]).map(Result::unwrap).collect();
    assert_eq!(keys, [[10], [11], [12]]);
}

#[test]
fn in_use() {
    let path = fresh("store_in_use").join("s");
    let store = Store::open(&path).unwrap();
    assert_eq!(Store::open(&path).err(), Some(Error::InUse));
    let view = store.read().unwrap();
    drop(store);
    assert_eq!(Store::open(&path).err(), Some(Error::InUse), "a view keeps it open");
    drop(view);
    Store::open(&path).unwrap();
}

#[test]
fn one_writer_at_a_time() {
    within(300, || {
        let store = Store::open(fresh("one_writer_at_a_time").join("s")).unwrap();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..50 {
                        let mut tx = store.write().unwrap();
                        let n: u32 = tx
                            .get(b"n")
                            .unwrap()
                            .map_or(0, |v| String::from_utf8(v).unwrap().parse().unwrap());
                        tx.set(b"n", format!("{}", n + 1).as_bytes()).unwrap();
                        tx.commit().unwrap();
                    }
                });
            }
        });
        assert_eq!(get(&store, "n"), Some("400".into()));
    })
}

#[test]
fn like_a_btreemap() {
    for seed in 0..10 {
        let (power, mut map, mut dice) = (Power::new(), Map::new(), Dice::new(seed));
        let mut store = open(&power).unwrap();
        for _ in 0..1500 {
            let mut tx = store.write().unwrap();
            let mut new = map.clone();
            for _ in 0..dice.below(10) {
                let key = format!("{}", dice.below(800)).into_bytes();
                if dice.chance(0.6) {
                    let length = if dice.chance(0.05) { dice.below(9000) } else { dice.below(100) };
                    let value = vec![dice.below(256) as u8; length];
                    assert_eq!(tx.set(&key, &value).unwrap(), new.insert(key, value).is_none());
                } else {
                    assert_eq!(tx.remove(&key).unwrap(), new.remove(&key).is_some());
                }
            }
            if dice.chance(0.8) {
                tx.commit().unwrap();
                map = new;
            } else {
                drop(tx);
            }
            if dice.chance(0.02) {
                drop(store);
                store = open(&power).unwrap();
            }
        }
        let view = store.read().unwrap();
        assert!(content(&view) == map, "seed {seed}");
        check::store(&view).unwrap();
        assert!(store.log_pages() < 100, "the log is cleared now and then");
    }
}

#[test]
fn the_file_doesnt_keep_growing() {
    let path = fresh("the_file_doesnt_keep_growing").join("s");
    let store = Store::open_with(
        &store::disk::Folder::new(path.parent().unwrap()),
        "s",
        Options { clear_at: 100, ..Options::default() },
    )
    .unwrap();
    let mut lengths = Vec::new();
    for round in 0..20 {
        let mut tx = store.write().unwrap();
        (0..2000u32).for_each(|n| _ = tx.set(&n.to_be_bytes(), &[round; 200]).unwrap());
        tx.commit().unwrap();
        let mut tx = store.write().unwrap();
        (0..2000u32).for_each(|n| assert!(tx.remove(&n.to_be_bytes()).unwrap()));
        tx.commit().unwrap();
        store.clear().unwrap();
        lengths.push((
            fs::metadata(&path).unwrap().len(),
            fs::metadata(path.with_extension("").with_file_name("s-log")).unwrap().len(),
        ));
    }
    assert_eq!(lengths[19], lengths[2], "{lengths:?}");
}

#[test]
fn tree_is_missing() {
    // The log alone only has what was changed lately.
    let power = Power::new();
    let store = open_long(&power);
    (0..200).for_each(|n| set(&store, &format!("{n}"), &"x".repeat(100)));
    assert!(store.clear().unwrap());
    set(&store, "1", "changed");
    let some = power.bytes("s-log");
    assert!(store.clear().unwrap());
    drop(store);
    for log in [some, power.bytes("s-log")] {
        power.put("s", Vec::new());
        power.put("s-log", log.clone());
        assert_eq!(open(&power).err(), Some(Error::Damaged(PageNo(0))));
        assert!(power.bytes("s").is_empty() && power.bytes("s-log") == log, "and nothing was changed");
    }
}
