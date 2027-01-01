mod common;

use common::Dice;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{self, *};
use std::sync::Arc;
use store::error::Error;
use store::page::{Page, PageNo};
use store::tree::{self, Change, MAX_KEY, MAX_VALUE, Pages, Range};
use store::{check, tree::FULL};

/// Pages in memory. It counts how many are read.
#[derive(Default)]
struct Memory {
    pages: Vec<Option<Arc<Page>>>,
    free: Vec<PageNo>,
    read: RefCell<u64>,
}

impl Pages for Memory {
    fn page(&self, no: PageNo) -> Result<Arc<Page>, Error> {
        *self.read.borrow_mut() += 1;
        self.pages.get(no.0 as usize).cloned().flatten().ok_or(Error::Damaged(no))
    }
}

impl Change for Memory {
    fn put(&mut self, no: PageNo, page: Page) -> Result<(), Error> {
        self.pages[no.0 as usize] = Some(Arc::new(page));
        Ok(())
    }

    fn take(&mut self) -> Result<PageNo, Error> {
        Ok(self.free.pop().unwrap_or_else(|| {
            self.pages.push(None);
            PageNo(self.pages.len() as u32 - 1)
        }))
    }

    fn free(&mut self, no: PageNo) -> Result<(), Error> {
        assert!(self.pages[no.0 as usize].take().is_some(), "freed twice");
        self.free.push(no);
        Ok(())
    }
}

struct Tree {
    pages: Memory,
    root: PageNo,
}

impl Tree {
    fn new() -> Tree {
        let mut pages = Memory { pages: vec![None], ..Memory::default() }; // page 0 is for the store
        let root = tree::new(&mut pages).unwrap();
        Tree { pages, root }
    }

    fn set(&mut self, key: &[u8], value: &[u8]) -> bool {
        tree::set(&mut self.pages, &mut self.root, key, value).unwrap()
    }

    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        tree::get(&self.pages, self.root, key).unwrap()
    }

    fn remove(&mut self, key: &[u8]) -> bool {
        tree::remove(&mut self.pages, &mut self.root, key).unwrap()
    }

    fn used(&self) -> usize {
        self.pages.pages.iter().flatten().count()
    }

    /// Everything is in order, and every page is used once.
    fn check(&self) -> check::Found {
        let found = check::tree(&self.pages, self.root).unwrap();
        assert_eq!(found.pages.iter().collect::<BTreeSet<_>>().len(), found.pages.len());
        assert_eq!(found.pages.len(), self.used(), "pages that nobody uses");
        found
    }

    fn range(&self, from: Bound<&[u8]>, to: Bound<&[u8]>) -> Vec<(Vec<u8>, Vec<u8>)> {
        let owned = |b: Bound<&[u8]>| b.map(<[u8]>::to_vec);
        Range::new(&self.pages, self.root, owned(from), owned(to)).collect::<Result<_, _>>().unwrap()
    }
}

fn number(n: u32) -> [u8; 4] {
    n.to_be_bytes()
}

#[test]
fn there_and_back() {
    let mut t = Tree::new();
    assert_eq!(t.get(b"a"), None);
    assert!(t.set(b"a", b"1"));
    assert!(t.set(b"b", b"2"));
    assert!(!t.set(b"a", b"3"));
    assert_eq!((t.get(b"a"), t.get(b"b"), t.get(b"c")), (Some(b"3".to_vec()), Some(b"2".to_vec()), None));
    assert_eq!(t.check().keys, 2);
}

#[test]
fn finds_one_among_many() {
    let mut t = Tree::new();
    for n in 0..100_000u32 {
        t.set(&number(n.wrapping_mul(2_654_435_761)), &number(n));
    }
    let found = t.check();
    assert_eq!((found.keys, found.depth), (100_000, 3));
    *t.pages.read.borrow_mut() = 0;
    for n in 0..1000u32 {
        assert_eq!(t.get(&number(n.wrapping_mul(2_654_435_761))), Some(number(n).to_vec()));
    }
    assert_eq!(*t.pages.read.borrow(), 3000, "three pages for each");
}

#[test]
fn in_the_order_of_the_bytes() {
    let mut t = Tree::new();
    let mut keys: Vec<&[u8]> = vec![b"b", b"a", b"", b"aa", b"a\0", b"\xFF", b"\0", b"a\xFF", b"B"];
    keys.iter().for_each(|k| assert!(t.set(k, k)));
    keys.sort();
    let all = t.range(Unbounded, Unbounded);
    assert_eq!(all.iter().map(|(k, _)| &k[..]).collect::<Vec<_>>(), keys);
    assert!(all.iter().all(|(k, v)| k == v));
}

#[test]
fn at_the_edges() {
    let mut t = Tree::new();
    let mut dice = Dice::new(1);
    let mut map = BTreeMap::new();
    for length in 0..=MAX_KEY {
        let key = vec![b'k'; length]; // each is the beginning of the next
        let value = dice.bytes(length % 7);
        t.set(&key, &value);
        map.insert(key, value);
    }
    for value in [0, 1, 990, 999, 1000, 1001, 4079, 4080, 4081, 8160, 8161, 100_000] {
        for key in [0, 1, 9, 10, 11, 500, MAX_KEY] {
            let (key, value) = (vec![0xFF; key], dice.bytes(value));
            t.set(&key, &value);
            t.check();
            assert_eq!(t.get(&key).as_ref(), Some(&value));
            map.insert(key, value);
        }
    }
    assert!(t.range(Unbounded, Unbounded).into_iter().eq(map));
}

#[test]
fn long_values() {
    let mut t = Tree::new();
    let value = Dice::new(1).bytes(MAX_VALUE);
    t.set(b"before", b"1");
    t.set(b"long", &value);
    t.set(b"z", b"2");
    assert!(t.get(b"long") == Some(value));
    assert!(t.used() > 4000);
    t.check();
    t.set(b"long", b"short");
    assert_eq!((t.get(b"long"), t.used()), (Some(b"short".to_vec()), 1));
    t.set(b"long", &vec![1; 50_000]);
    assert!(t.remove(b"long"));
    assert_eq!(t.used(), 1);
}

#[test]
fn too_long() {
    let mut t = Tree::new();
    let mut try_it = |key: usize, value: usize| {
        tree::set(&mut t.pages, &mut t.root, &vec![0; key], &vec![0; value])
            .is_err_and(|e| e == Error::TooLong)
    };
    assert!(try_it(MAX_KEY + 1, 0) && try_it(0, MAX_VALUE + 1) && !try_it(MAX_KEY, 0));
    assert_eq!(t.get(&vec![0; MAX_KEY + 1]), None);
    assert!(!t.remove(&vec![0; MAX_KEY + 1]));
}

#[test]
fn loading_in_order_fills_the_pages() {
    let mut t = Tree::new();
    for n in 0..50_000 {
        t.set(&number(n), &[7; 20]);
    }
    let full = 50_000.0 * (4 + 20 + 6 + 2) as f64 / (t.check().pages.len() * FULL) as f64;
    assert!(full > 0.9, "only {:.0}% full", full * 100.0);
}

#[test]
fn ranges() {
    let mut t = Tree::new();
    let mut map = BTreeMap::new();
    for n in 0..3000 {
        let key = number(n * 2).to_vec(); // only even ones
        t.set(&key, &[1; 30]);
        map.insert(key, vec![1; 30]);
    }
    let mut dice = Dice::new(1);
    for _ in 0..3000 {
        let mut bound = || {
            let key = number(dice.below(6010) as u32).to_vec();
            [Included(key.clone()), Excluded(key), Unbounded][dice.below(3)].clone()
        };
        let (from, to) = (bound(), bound());
        let as_slice = |b: &Bound<Vec<u8>>| -> Bound<Vec<u8>> { b.clone() };
        // `BTreeMap` panics if the end is before the beginning. We say: there's nothing.
        let inside = |k: &Vec<u8>| {
            (match &from {
                Included(f) => k >= f,
                Excluded(f) => k > f,
                Unbounded => true,
            }) && match &to {
                Included(t) => k <= t,
                Excluded(t) => k < t,
                Unbounded => true,
            }
        };
        let expected = map.iter().filter(|(k, _)| inside(k));
        let range = Range::new(&t.pages, t.root, as_slice(&from), as_slice(&to));
        assert!(
            range.map(Result::unwrap).eq(expected.map(|(k, v)| (k.clone(), v.clone()))),
            "{from:?} {to:?}"
        );
    }
}

#[test]
fn like_a_btreemap() {
    let count = if cfg!(debug_assertions) { 60_000 } else { 1_000_000 };
    for seed in 0..4 {
        let (mut t, mut map, mut dice) = (Tree::new(), BTreeMap::new(), Dice::new(seed));
        let keys = [50, 1000, 20_000, 300_000][seed as usize];
        // First more and more, then fewer and fewer, and again.
        for i in 0..count / 4 {
            let growing = i / (count / 20) % 2 == 0;
            let n = dice.below(keys);
            // Short keys, and some with the same long beginning
            let mut key = if n % 5 == 0 { vec![b'x'; 200 + n % 800] } else { Vec::new() };
            key.extend(format!("{n}").as_bytes());
            if dice.chance(if growing { 0.7 } else { 0.25 }) {
                let length = if dice.chance(0.01) { dice.below(20_000) } else { dice.below(60) };
                let value = vec![dice.below(256) as u8; length];
                assert_eq!(t.set(&key, &value), map.insert(key, value).is_none());
            } else if dice.chance(0.9) {
                assert_eq!(t.remove(&key), map.remove(&key).is_some());
            } else {
                assert_eq!(t.get(&key).as_ref(), map.get(&key));
            }
            if i % (count / 100) == 0 {
                assert_eq!(t.check().keys, map.len() as u64);
            }
        }
        assert!(t.range(Unbounded, Unbounded).into_iter().eq(map), "seed {seed}");
    }
}

// ---- Deleting ----

#[test]
fn remove_everything() {
    for how in 0..3 {
        let mut t = Tree::new();
        let mut keys: Vec<_> = (0..20_000).map(number).collect();
        keys.iter().for_each(|k| _ = t.set(k, &[1; 40]));
        let mut dice = Dice::new(1);
        match how {
            0 => {}
            1 => keys.reverse(),
            _ => (1..keys.len()).rev().for_each(|i| keys.swap(i, dice.below(i + 1))),
        }
        for (i, key) in keys.iter().enumerate() {
            assert!(t.remove(key));
            assert!(!t.remove(key));
            if i % 500 == 0 {
                t.check();
            }
        }
        assert_eq!((t.check().depth, t.used()), (1, 1), "one empty page is left");
    }
}

#[test]
fn nearly_everything_removed() {
    // One of a hundred stays. Then there should be far fewer pages, too.
    let mut t = Tree::new();
    (0..50_000).for_each(|n| _ = t.set(&number(n), &[1; 40]));
    let before = t.used();
    (0..50_000).filter(|n| n % 100 != 0).for_each(|n| assert!(t.remove(&number(n))));
    assert!(t.used() * 20 < before, "{} of {before} pages", t.used());
    assert_eq!(t.check().keys, 500);
}

#[test]
fn fill_and_empty_again() {
    let mut t = Tree::new();
    let mut dice = Dice::new(1);
    let mut lengths = Vec::new();
    for round in 0..50 {
        for _ in 0..2000 {
            let length = dice.below(300);
            t.set(&number(dice.below(5000) as u32), &vec![round; length]);
        }
        for n in 0..5000 {
            t.remove(&number(n));
        }
        assert_eq!(t.used(), 1);
        lengths.push(t.pages.pages.len());
    }
    assert!(lengths[49] < lengths[1] * 5 / 4, "it keeps growing: {lengths:?}");
}

#[test]
fn a_neighbour_with_long_keys() {
    // Branches with very long keys: only three or four fit, so merging them rarely works.
    let mut dice = Dice::new(1);
    let long = |n: usize| [&[b'x'; 1000][..], &number(n as u32)].concat();
    for seed in 0..20 {
        let mut t = Tree::new();
        let mut here = BTreeSet::new();
        for _ in 0..3000 {
            let n = dice.below(300);
            let growing = here.len() < 20 || dice.chance(0.5) && seed % 2 == 0;
            if growing {
                assert_eq!(t.set(&long(n), b"v"), here.insert(n))
            } else {
                assert_eq!(t.remove(&long(n)), here.remove(&n))
            }
            t.check();
        }
        here.iter().for_each(|n| assert!(t.remove(&long(*n))));
        assert_eq!(t.used(), 1);
    }
}
