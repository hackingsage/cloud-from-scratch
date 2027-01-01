//! What does "saved" cost?  cargo run --release --example saved -- FOLDER
//!
//! Writes 4 KiB behind each other, 500 times, and waits for the disk in three ways.

use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::time::Instant;

fn main() -> std::io::Result<()> {
    let path = PathBuf::from(std::env::args().nth(1).unwrap_or(".".into())).join("saved.tmp");
    type Save = fn(&File) -> std::io::Result<()>;
    let ways: [(&str, Save); 3] =
        [("only write", |_| Ok(())), ("and sync_data", File::sync_data), ("and sync_all", File::sync_all)];
    for (name, save) in ways {
        let file = File::create(&path)?;
        let mut times = Vec::new();
        for i in 0..500 {
            let begin = Instant::now();
            file.write_all_at(&[i as u8; 4096], i * 4096)?;
            save(&file)?;
            times.push(begin.elapsed());
        }
        times.sort();
        println!("{name:14} {:9.1?}, slowest 1%: {:9.1?}", times[250], times[495]);
    }
    fs::remove_file(path)
}
