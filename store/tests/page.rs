mod common;
#[path = "common/power.rs"]
mod power;

use common::{Dice, fresh};
use power::Power;
use std::collections::HashSet;
use std::io::ErrorKind;
use std::process::Command;
use store::disk::{Disk, Folder};
use store::page::{PAGE, Page, PageNo};

#[test]
fn page_at_the_wrong_place() {
    let mut page = Page::default();
    page.bytes_mut()[100] = 7;
    page.seal(PageNo(5));
    assert!(page.is_whole(PageNo(5)));
    assert!(!page.is_whole(PageNo(6)));
    // A page full of zeros isn't whole either. That's what a hole in a file looks like.
    assert!(!Page::default().is_whole(PageNo(0)));
}

#[test]
fn every_flipped_bit_is_found() {
    let mut page = Page::default();
    page.bytes_mut()[4..].copy_from_slice(&Dice::new(1).bytes(PAGE - 4));
    page.seal(PageNo(5));
    for bit in 0..PAGE * 8 {
        page.bytes_mut()[bit / 8] ^= 1 << (bit % 8);
        assert!(!page.is_whole(PageNo(5)), "bit {bit}");
        page.bytes_mut()[bit / 8] ^= 1 << (bit % 8);
    }
    assert!(page.is_whole(PageNo(5)));
}

#[test]
fn real_files() {
    let path = fresh("real_files");
    let file = Folder::new(&path).open("f").unwrap();
    file.write_at(b"hello", 3).unwrap();
    file.save().unwrap();
    let mut space = [9; 10];
    assert_eq!((file.length().unwrap(), file.read_at(&mut space, 0).unwrap()), (8, 8));
    assert_eq!(&space, b"\0\0\0hello\x09\x09");
    file.cut(4).unwrap();
    assert_eq!((file.length().unwrap(), file.read_at(&mut space, 4).unwrap()), (4, 0));
}

#[test]
fn second_one_is_refused() {
    let path = fresh("second_one_is_refused");
    let first = Folder::new(&path).open("f").unwrap();
    assert_eq!(Folder::new(&path).open("f").err().unwrap().kind(), ErrorKind::WouldBlock);
    let again = || {
        Command::new(std::env::current_exe().unwrap())
            .args(["in_another_process", "--exact"])
            .env("SECOND_ONE", &path)
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(again(), Some(42));
    drop(first);
    assert_eq!(again(), Some(1));
    Folder::new(&path).open("f").unwrap();
}

#[test]
fn in_another_process() {
    if let Ok(path) = std::env::var("SECOND_ONE") {
        let error = Folder::new(path.as_ref()).open("f").err().map(|e| e.kind());
        std::process::exit(if error == Some(ErrorKind::WouldBlock) { 42 } else { 1 });
    }
}

// ---- And is the disk that loses power any good? ----

#[test]
fn saved_is_saved() {
    for seed in 0..200 {
        let mut dice = Dice::new(seed);
        let power = Power::new();
        let file = power.open("f").unwrap();
        power.save_folder().unwrap();
        file.write_at(&[1; 2000], 0).unwrap();
        file.save().unwrap();
        file.write_at(&[2; 512], 2048).unwrap();
        let after = power.after_the_cut(&mut dice).bytes("f");
        assert!(after[..2000] == [1; 2000], "seed {seed}");
    }
}

#[test]
fn unsaved_comes_in_any_combination() {
    let mut seen = HashSet::new();
    for seed in 0..2000 {
        let mut dice = Dice::new(seed);
        let power = Power::new();
        let file = power.open("f").unwrap();
        power.save_folder().unwrap();
        file.write_at(&[1; 3 * 512], 0).unwrap();
        file.save().unwrap();
        file.write_at(&[2; 3 * 512], 0).unwrap();
        file.write_at(&[3; 512], 0).unwrap();
        file.cut(4 * 512).unwrap();
        let after = power.after_the_cut(&mut dice).bytes("f");
        assert!(after.chunks(512).all(|b| b.iter().all(|x| *x == b[0])), "never half a block");
        seen.insert(after.chunks(512).map(|b| b[0]).collect::<Vec<_>>());
    }
    // The first block has three versions, the others two each, and the file is long or short.
    assert_eq!(seen.len(), 3 * 2 * 2 * 2, "{seen:?}");
}

#[test]
fn folder_not_saved() {
    let there = |saved: bool, seed| {
        let power = Power::new();
        let file = power.open("f").unwrap();
        file.write_at(b"x", 0).unwrap();
        file.save().unwrap();
        if saved {
            power.save_folder().unwrap();
        }
        !power.after_the_cut(&mut Dice::new(seed)).bytes("f").is_empty()
    };
    assert!((0..100).all(|seed| there(true, seed)));
    assert!((0..100).any(|seed| there(false, seed)) && (0..100).any(|seed| !there(false, seed)));
}

#[test]
fn nothing_works_after_the_cut() {
    let power = Power::new();
    let file = power.open("f").unwrap();
    power.cut_after(1);
    file.write_at(b"a", 0).unwrap();
    assert!(file.write_at(b"b", 1).is_err()); // in the middle of this
    assert!(file.save().is_err() && file.read_at(&mut [0], 0).is_err() && file.length().is_err());
    assert!(power.open("g").is_err() && power.save_folder().is_err());
    // With a new one, everything works again.
    let after = power.after_the_cut(&mut Dice::new(1));
    after.open("f").unwrap().write_at(b"c", 0).unwrap();
}

#[test]
fn a_failed_save_is_reported_once() {
    // Like Linux: the second save has nothing to do, and says that all is well.
    let lost = (0..100).filter(|seed| {
        let power = Power::new();
        let file = power.open("f").unwrap();
        power.save_folder().unwrap();
        power.fail_save(0);
        file.write_at(b"x", 0).unwrap();
        assert!(file.save().is_err());
        assert!(file.save().is_ok());
        power.after_the_cut(&mut Dice::new(*seed)).bytes("f") != b"x"
    });
    assert!((10..90).contains(&lost.count()));
}

#[test]
fn the_disk_gets_full() {
    let power = Power::new();
    let file = power.open("f").unwrap();
    power.full_after(6);
    file.write_at(b"1234", 0).unwrap();
    assert_eq!(file.write_at(b"5678", 4).unwrap_err().kind(), ErrorKind::StorageFull);
    assert_eq!(power.bytes("f"), b"123456");
}

#[test]
fn written_again_is_saved() {
    for seed in 0..100 {
        let power = Power::new();
        let file = power.open("f").unwrap();
        power.save_folder().unwrap();
        power.fail_save(0);
        file.write_at(&[1; 1500], 0).unwrap();
        assert!(file.save().is_err());
        file.write_at(&[1; 1000], 0).unwrap();
        file.write_at(&[1; 500], 1000).unwrap();
        file.save().unwrap();
        assert_eq!(power.after_the_cut(&mut Dice::new(seed)).bytes("f"), [1; 1500]);
    }
}

#[test]
fn a_cut_doesnt_come_back() {
    for seed in 0..100 {
        let power = Power::new();
        let file = power.open("f").unwrap();
        power.save_folder().unwrap();
        file.write_at(&[1; 9000], 0).unwrap();
        file.save().unwrap();
        file.cut(10).unwrap();
        file.write_at(&[2; 2000], 10).unwrap();
        power.fail_save(0);
        assert!(file.save().is_err());
        let now = power.bytes("f");
        file.write_at(&now, 0).unwrap();
        file.save().unwrap();
        assert!(power.after_the_cut(&mut Dice::new(seed)).bytes("f").starts_with(&now), "seed {seed}");
    }
}
