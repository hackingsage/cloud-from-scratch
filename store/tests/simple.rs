mod common;

use common::fresh;
use std::collections::BTreeMap;
use std::fs;
use store::simple::Simple;

type Map = BTreeMap<Vec<u8>, Vec<u8>>;

#[test]
fn there_and_back() {
    let mut s = Simple::open(&fresh("there_and_back").join("s")).unwrap();
    assert_eq!(s.get(b"a"), None);
    s.set(b"a", b"1").unwrap();
    s.set(b"b", b"").unwrap();
    s.set(b"a", b"2").unwrap();
    assert_eq!((s.get(b"a"), s.get(b"b")), (Some(&b"2"[..]), Some(&b""[..])));
    assert!(s.remove(b"a").unwrap());
    assert!(!s.remove(b"a").unwrap());
    assert_eq!(s.get(b"a"), None);
}

#[test]
fn opens_again() {
    let path = fresh("opens_again").join("s");
    let mut s = Simple::open(&path).unwrap();
    s.set(b"stays", b"yes").unwrap();
    s.set(b"goes", b"no").unwrap();
    s.remove(b"goes").unwrap();
    drop(s);
    let s = Simple::open(&path).unwrap();
    assert_eq!((s.get(b"stays"), s.get(b"goes")), (Some(&b"yes"[..]), None));
}

/// Some changes, and after each of them: how long is the file, and what's in the store?
fn history(path: &std::path::Path) -> Vec<(u64, Map)> {
    let (mut s, mut map) = (Simple::open(path).unwrap(), BTreeMap::new());
    let mut all = vec![(0, map.clone())];
    for (key, value) in
        [("a", Some("1")), ("b", Some("")), ("a", Some("a longer one")), ("b", None), ("c", Some("3"))]
    {
        match value {
            Some(value) => {
                s.set(key.as_bytes(), value.as_bytes()).unwrap();
                map.insert(key.into(), value.into());
            }
            None => {
                s.remove(key.as_bytes()).unwrap();
                map.remove(key.as_bytes());
            }
        }
        all.push((fs::metadata(path).unwrap().len(), map.clone()));
    }
    all
}

fn content(s: &Simple) -> Map {
    [b"a", b"b", b"c"].iter().filter_map(|k| Some((k.to_vec(), s.get(*k)?.to_vec()))).collect()
}

#[test]
fn cut_off_at_every_length() {
    let path = fresh("cut_off_at_every_length").join("s");
    let history = history(&path);
    let bytes = fs::read(&path).unwrap();
    for length in 0..=bytes.len() {
        fs::write(&path, &bytes[..length]).unwrap();
        let expected = &history.iter().rfind(|(end, _)| *end <= length as u64).unwrap().1;
        assert_eq!(&content(&Simple::open(&path).unwrap()), expected, "{length} of {} bytes", bytes.len());
        // And it goes on from there.
        Simple::open(&path).unwrap().set(b"c", b"after the cut").unwrap();
        let mut expected = expected.clone();
        expected.insert(b"c".to_vec(), b"after the cut".to_vec());
        assert_eq!(content(&Simple::open(&path).unwrap()), expected);
    }
}

#[test]
fn a_wrong_byte_ends_it() {
    let path = fresh("a_wrong_byte_ends_it").join("s");
    let history = history(&path);
    let bytes = fs::read(&path).unwrap();
    for at in 0..bytes.len() {
        let mut wrong = bytes.clone();
        wrong[at] ^= 1;
        fs::write(&path, &wrong).unwrap();
        let expected = &history.iter().rfind(|(end, _)| *end <= at as u64).unwrap().1;
        assert_eq!(&content(&Simple::open(&path).unwrap()), expected, "byte {at}");
    }
}
