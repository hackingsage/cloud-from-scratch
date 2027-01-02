//! Damaged files, and files that somebody has made to do harm: an error, or the right answer, but never a panic, an endless
//! loop, or wrong data.
//!
//!     STRANGE=100000 cargo test --release --test strange

mod common;
#[path = "common/power.rs"]
mod power;

use common::{Dice, fresh, within};
use power::Power;
use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;
use store::crc::crc32c;
use store::page::{PAGE, Page, PageNo};
use store::{Error, Options, Store, View, check};

type Map = BTreeMap<Vec<u8>, Vec<u8>>;

fn rounds(default: u64) -> u64 {
    // In debug mode, everything takes ten times as long. But it also finds numbers that run over.
    let default = if cfg!(debug_assertions) { default / 10 } else { default };
    std::env::var("STRANGE").map_or(default, |n| n.parse().unwrap())
}

fn open(tree: &[u8], log: &[u8]) -> Result<Store, Error> {
    let power = Power::new();
    power.put("s", tree.to_vec());
    power.put("s-log", log.to_vec());
    Store::open_with(&power, "s", Options { cache_pages: 50, clear_at: 30, patience: Duration::ZERO })
}

/// Long and short values, a branch, and free pages. Everything is in the tree's file, and three more commits are in the log.
fn good() -> (Vec<u8>, Vec<u8>, Vec<Map>) {
    let power = Power::new();
    let store = Store::open_with(&power, "s", Options::default()).unwrap();
    let (mut map, mut dice) = (Map::new(), Dice::new(1));
    let mut states = Vec::new();
    for n in 0..4 {
        let mut tx = store.write().unwrap();
        for _ in 0..if n == 0 { 400 } else { 5 } {
            let length = if dice.chance(0.05) { 9000 } else { 60 };
            let (key, value) = (format!("{}", dice.below(1000)).into_bytes(), dice.bytes(length));
            tx.set(&key, &value).unwrap();
            map.insert(key, value);
        }
        for _ in 0..20 {
            let key = format!("{}", dice.below(1000)).into_bytes();
            tx.remove(&key).unwrap();
            map.remove(&key);
        }
        tx.commit().unwrap();
        if n == 0 {
            assert!(store.clear().unwrap());
        }
        states.push(map.clone());
    }
    check::store(&store.read().unwrap()).unwrap();
    (power.bytes("s"), power.bytes("s-log"), states)
}

/// Reads everything, in two ways. Each answer is right, or an error.
fn right_or_an_error(view: &View, states: &[&Map]) {
    let mut possible: Vec<&&Map> = states.iter().collect();
    for n in 0..1000 {
        let key = format!("{n}").into_bytes();
        if let Ok(value) = view.get(&key) {
            possible.retain(|map| map.get(&key) == value.as_ref());
        }
    }
    let mut before: Option<Vec<u8>> = None;
    for entry in view.range(..) {
        let Ok((key, value)) = entry else { break };
        // Nothing is left out before an error.
        possible.retain(|map| {
            map.get(&key) == Some(&value)
                && map.range::<Vec<u8>, _>(..&key).next_back().map(|(k, _)| k) == before.as_ref()
        });
        before = Some(key);
    }
    assert!(!possible.is_empty(), "wrong data, without an error");
}

#[test]
fn damaged_tree() {
    let (tree, _, states) = good();
    let power = Power::new();
    power.put("s", tree.clone());
    let header = {
        // A log that belongs to it, without commits
        let log = good_log_header(&tree);
        power.put("s-log", log.clone());
        log
    };
    let count = tree.len() / PAGE;
    for seed in 0..rounds(3000) {
        let (mut dice, mut bytes) = (Dice::new(seed), tree.clone());
        for _ in 0..1 + dice.below(3) {
            let (a, b) = (dice.below(count) * PAGE, dice.below(count) * PAGE);
            match dice.below(5) {
                0 => bytes[a + dice.below(PAGE)] ^= 1 << dice.below(8),
                1 => {
                    let (at, length) = (dice.below(PAGE), dice.below(600));
                    let end = (at + length).min(PAGE);
                    let rubbish = dice.bytes(end - at);
                    bytes[a + at..a + end].copy_from_slice(&rubbish);
                }
                2 => bytes.copy_within(a..a + PAGE, b),
                3 => bytes[a..a + PAGE].fill(0),
                _ => {
                    let page = bytes[a..a + PAGE].to_vec();
                    bytes.copy_within(b..b + PAGE, a);
                    bytes[b..b + PAGE].copy_from_slice(&page);
                }
            }
        }
        if dice.chance(0.2) {
            bytes.truncate(dice.below(bytes.len()).max(1));
        }
        match open(&bytes, &header) {
            Ok(store) => right_or_an_error(&store.read().unwrap(), &[&states[0]]),
            Err(e) => assert!(matches!(e, Error::Damaged(_)), "{e}"),
        }
    }
}

/// The header of a log without entries, for this tree. The format is written down in `log.rs`.
fn good_log_header(tree: &[u8]) -> Vec<u8> {
    let mut header =
        [&b"storelog"[..], &tree[20..28], &7u64.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes()]
            .concat();
    header.extend(crc32c(0, &header).to_le_bytes());
    header
}

#[test]
fn damaged_log() {
    let (tree, log, states) = good();
    let all: Vec<&Map> = states.iter().collect();
    for seed in 0..rounds(3000) {
        let (mut dice, mut bytes) = (Dice::new(seed), log.clone());
        let at = dice.below(bytes.len());
        match dice.below(4) {
            0 => bytes[at] ^= 1 << dice.below(8),
            1 => bytes.truncate(at),
            2 => {
                let end = (at + dice.below(9000)).min(bytes.len());
                bytes[at..end].fill(dice.below(256) as u8);
            }
            _ => {
                let to = dice.below(bytes.len());
                let length = dice.below(bytes.len() - at.max(to));
                bytes.copy_within(at..at + length, to);
            }
        }
        match open(&tree, &bytes) {
            Ok(store) => {
                let view = store.read().unwrap();
                check::store(&view).unwrap(); // a log that's cut off is nothing bad
                right_or_an_error(&view, &all);
            }
            Err(e) => assert!(matches!(e, Error::Damaged(_)), "{e}"),
        }
    }
}

/// How much memory this program has used at most, in MiB
fn most_memory() -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() / 1024
}

/// Does everything that one can do. Only panics and endless loops are wrong.
fn use_it(store: &Store, dice: &mut Dice) {
    let view = store.read().unwrap();
    for n in 0..50 {
        let _ = view.get(format!("{}", n * 20).as_bytes());
    }
    let _ = view.range(..).take(3000).filter(|e| e.is_err()).count();
    let _ = check::store(&view);
    let Ok(mut tx) = store.write() else { return };
    for _ in 0..30 {
        let key = format!("{}", dice.below(1000)).into_bytes();
        let length = if dice.chance(0.1) { 9000 } else { dice.below(900) };
        let _ = if dice.chance(0.5) { tx.set(&key, &vec![1; length]) } else { tx.remove(&key) };
    }
    let _ = tx.commit();
    let _ = store.clear();
}

#[test]
fn whole_but_wrong() {
    // The checksums are right. So nothing protects us but our own eyes.
    let (tree, _, _) = good();
    let header = good_log_header(&tree);
    within(3000, || {
        for seed in 0..rounds(3000) {
            let (mut dice, mut bytes) = (Dice::new(seed), tree.clone());
            for _ in 0..1 + dice.below(4) {
                // Mostly the first ones, because everybody comes along there
                let no = if dice.chance(0.5) { dice.below(3) } else { dice.below(bytes.len() / PAGE) };
                let mut page = Page::default();
                page.bytes_mut().copy_from_slice(&bytes[no * PAGE..][..PAGE]);
                let data = page.bytes_mut();
                for _ in 0..1 + dice.below(3) {
                    // Numbers in the front part, which has counts, children and places. Small ones are the interesting ones.
                    let front = if dice.chance(0.7) { 60 } else { PAGE - 8 };
                    let at = 4 + dice.below(front);
                    let number = match dice.below(4) {
                        0 => u32::MAX - dice.below(3) as u32,
                        1 => dice.below(1 << 32) as u32,
                        _ => dice.below(100) as u32,
                    };
                    let size = [1, 2, 4][dice.below(3)];
                    data[at..at + size].copy_from_slice(&number.to_le_bytes()[..size]);
                }
                page.seal(PageNo(no as u32));
                bytes[no * PAGE..][..PAGE].copy_from_slice(page.bytes());
            }
            if let Ok(store) = open(&bytes, &header) {
                use_it(&store, &mut dice);
            }
        }
    });
    assert!(most_memory() < 300, "{} MiB", most_memory());
}

#[test]
fn a_log_that_wants_too_much() {
    // A right log whose only page is number four billion. Writing it there would make a file of 16 TiB.
    let (tree, _, _) = good();
    let mut log = good_log_header(&tree);
    let no = PageNo(u32::MAX - 1);
    let mut page = Page::default();
    page.seal(no);
    let mut entry =
        [&no.0.to_le_bytes()[..], &5u32.to_le_bytes(), &7u64.to_le_bytes(), &1u32.to_le_bytes()].concat();
    entry.extend(crc32c(crc32c(0, &entry), &page.bytes()[..4]).to_le_bytes());
    log.extend(entry);
    log.extend(page.bytes());
    assert_eq!(open(&tree, &log).err(), Some(Error::Damaged(PageNo(0))));
}

#[test]
fn not_a_store() {
    let path = fresh("not_a_store");
    let text = "Dear diary,\n".repeat(1000);
    fs::write(path.join("text"), &text).unwrap();
    assert_eq!(Store::open(path.join("text")).err(), Some(Error::Damaged(PageNo(0))));
    assert_eq!(fs::read_to_string(path.join("text")).unwrap(), text, "unchanged");
    fs::write(path.join("other-log"), &text).unwrap();
    assert_eq!(Store::open(path.join("other")).err(), Some(Error::Damaged(PageNo(0))), "somebody else's log");
    assert_eq!(fs::read_to_string(path.join("other-log")).unwrap(), text, "unchanged");
    fs::create_dir(path.join("folder")).unwrap();
    assert!(matches!(Store::open(path.join("folder")), Err(Error::Io(_))));
    assert!(matches!(Store::open(path.join("not/there")), Err(Error::Io(_))));
    // An empty file is fine. It becomes a store.
    fs::write(path.join("empty"), "").unwrap();
    assert!(Store::open(path.join("empty")).unwrap().read().unwrap().is_empty());
}

/// A tree with one leaf that somebody has put together by hand: page 0 says how many keys there should be.
fn by_hand(keys: u64, cells: &[Vec<u8>]) -> Vec<u8> {
    let (tree, _, _) = good();
    let mut head = Page::default();
    head.bytes_mut()[..48].copy_from_slice(&tree[..48]);
    head.bytes_mut()[28..40].fill(0);
    (head.bytes_mut()[28], head.bytes_mut()[32]) = (2, 1); // two pages, and page 1 is the root
    head.bytes_mut()[40..48].copy_from_slice(&keys.to_le_bytes());
    head.seal(PageNo(0));
    let mut leaf = Page::default();
    let bytes = leaf.bytes_mut();
    (bytes[4], bytes[6]) = (1, cells.len() as u8);
    let mut end = PAGE;
    for (i, cell) in cells.iter().enumerate() {
        end -= cell.len();
        bytes[end..end + cell.len()].copy_from_slice(cell);
        bytes[16 + 2 * i..][..2].copy_from_slice(&(end as u16).to_le_bytes());
    }
    leaf.seal(PageNo(1));
    [&head.bytes()[..], leaf.bytes()].concat()
}

fn cell(key: &[u8], value: &[u8]) -> Vec<u8> {
    [&(key.len() as u16).to_le_bytes()[..], &(value.len() as u32).to_le_bytes(), key, value].concat()
}

#[test]
fn a_wrong_number_of_keys() {
    let tree = by_hand(0, &[cell(b"a", b"1")]);
    let store = open(&tree, &good_log_header(&tree)).unwrap();
    assert!(check::store(&store.read().unwrap()).is_err());
    let mut tx = store.write().unwrap();
    assert_eq!(tx.remove(b"a"), Err(Error::Damaged(PageNo(0))), "one less than none");
    assert_eq!(tx.commit(), Err(Error::Damaged(PageNo(0))), "so nothing of this happens");
    let tree = by_hand(u64::MAX, &[cell(b"a", b"1")]);
    let store = open(&tree, &good_log_header(&tree)).unwrap();
    assert_eq!(store.write().unwrap().set(b"b", b""), Err(Error::Damaged(PageNo(0))));
}

#[test]
fn entries_larger_than_ours() {
    // We'd give such values pages of their own. But a page like this can still be read, so splitting it must work.
    for sizes in [[3900, 50], [50, 3900], [2000, 2000]] {
        for key in [b"a", b"c", b"e"] {
            let cells = [cell(b"b", &vec![1; sizes[0]]), cell(b"d", &vec![2; sizes[1]])];
            let tree = by_hand(2, &cells);
            let store = open(&tree, &good_log_header(&tree)).unwrap();
            let mut tx = store.write().unwrap();
            tx.set(key, &[3; 990]).unwrap();
            tx.commit().unwrap();
            let view = store.read().unwrap();
            check::store(&view).unwrap();
            assert_eq!(view.get(b"b").unwrap().unwrap().len(), sizes[0]);
            assert_eq!(view.get(key).unwrap().unwrap().len(), 990);
        }
    }
}

#[test]
fn the_same_child_twice() {
    // Each page is right by itself. But both children of the root are the same leaf. With 30 such levels below each other,
    // walking through a tree with a single key would take a billion steps.
    let mut tree = by_hand(1, &[cell(b"a", b"1")]);
    let leaf = tree[PAGE..].to_vec();
    let mut second = Page::default();
    second.bytes_mut().copy_from_slice(&leaf);
    second.seal(PageNo(2));
    let mut root = Page::default();
    let bytes = root.bytes_mut();
    (bytes[4], bytes[6], bytes[8]) = (2, 1, 2); // a branch with one key, and its first child is page 2
    let entry = [&1u16.to_le_bytes()[..], &2u32.to_le_bytes(), b"m"].concat(); // and the other one as well
    bytes[PAGE - entry.len()..].copy_from_slice(&entry);
    bytes[16..18].copy_from_slice(&((PAGE - entry.len()) as u16).to_le_bytes());
    root.seal(PageNo(1));
    let mut head = Page::default();
    head.bytes_mut().copy_from_slice(&tree[..PAGE]);
    head.bytes_mut()[28] = 3;
    head.seal(PageNo(0));
    tree = [&head.bytes()[..], root.bytes(), second.bytes()].concat();
    let store = open(&tree, &good_log_header(&tree)).unwrap();
    let view = store.read().unwrap();
    let all: Vec<_> = view.range(..).collect();
    assert_eq!(all, [Ok((b"a".to_vec(), b"1".to_vec())), Err(Error::Damaged(PageNo(2)))]);
    assert!(check::store(&view).is_err());
}

#[test]
fn damaged_while_its_running() {
    // A page in the log goes bad. Clearing notices that. From then on, nothing may be confirmed: after the next opening,
    // everything behind the damaged page would be gone.
    let power = Power::new();
    let options = || Options { cache_pages: 50, clear_at: 20, patience: Duration::ZERO };
    let store = Store::open_with(&power, "s", options()).unwrap();
    let set = |n: u32| {
        let mut tx = store.write()?;
        tx.set(format!("{n}").as_bytes(), &[b'Q'; 6000])?;
        tx.commit()
    };
    set(0).unwrap();
    let mut log = power.bytes("s-log");
    let at = log.windows(50).rposition(|w| w == [b'Q'; 50]).unwrap();
    log[at] ^= 1;
    power.put("s-log", log);
    let confirmed = (1..200).take_while(|n| set(*n).is_ok()).count();
    assert!(confirmed < 20, "{confirmed} more were confirmed");
    assert_eq!(store.write().err(), Some(Error::Broken));
    assert_eq!(store.read().unwrap().len(), confirmed as u64 + 1, "reading still works");
}

#[test]
fn damaged_after_some_was_copied() {
    // Pages were copied into the tree's file, but a view keeps the log from beginning again. Then an early entry goes bad. All
    // before it is an old state, and would be put over newer pages.
    let power = Power::new();
    let store =
        Store::open_with(&power, "s", Options { patience: Duration::ZERO, ..Options::default() }).unwrap();
    let (mut map, mut states) = (Map::new(), vec![Map::new()]);
    let mut commit = |changes: Vec<(String, Vec<u8>)>| {
        let mut tx = store.write().unwrap();
        for (key, value) in changes {
            tx.set(key.as_bytes(), &value).unwrap();
            map.insert(key.into_bytes(), value);
        }
        tx.commit().unwrap();
        states.push(map.clone());
    };
    // Five places far away from each other. Then each commit changes only one of them.
    commit((0..50).map(|n| (format!("{n:02}"), vec![0; 900])).collect());
    assert!(store.clear().unwrap()); // from here on, the log has only what was changed later
    (1..20).for_each(|n| commit(vec![(format!("{:02}", n % 5 * 10), vec![n; 900])]));
    let view = store.read().unwrap();
    commit(vec![("00".into(), vec![20; 900])]);
    assert!(!store.clear().unwrap());
    drop((view, store));
    let (tree, log) = (power.bytes("s"), power.bytes("s-log"));
    let (mut right, mut errors) = (0, 0);
    for entry in 0..(log.len() - 32) / 4120 {
        let mut log = log.clone();
        log[32 + entry * 4120 + 2000] ^= 1;
        match open(&tree, &log) {
            Err(e) => {
                assert_eq!(e, Error::Damaged(PageNo(0)));
                errors += 1;
            }
            Ok(store) => {
                let now: Map = store.read().unwrap().range(..).map(Result::unwrap).collect();
                assert!(states.contains(&now), "a mixture, with entry {entry} damaged");
                right += 1;
            }
        }
    }
    assert!(errors > 0 && right > 0, "{right} right, {errors} errors");
}

#[test]
fn damage_that_a_reader_finds() {
    let power = Power::new();
    let options = Options { cache_pages: 0, clear_at: 1 << 40, patience: Duration::ZERO };
    let store = Store::open_with(&power, "s", options).unwrap();
    let mut tx = store.write().unwrap();
    tx.set(b"a", &[b'Q'; 6000]).unwrap();
    tx.commit().unwrap();
    let mut log = power.bytes("s-log");
    let at = log.windows(50).rposition(|w| w == [b'Q'; 50]).unwrap();
    log[at] ^= 1;
    power.put("s-log", log);
    assert!(matches!(store.read().unwrap().get(b"a"), Err(Error::Damaged(_))));
    assert_eq!(store.write().err(), Some(Error::Broken), "now it knows, so it confirms nothing any more");
}
