//! The first attempt: each change goes to the end of a file, and everything is also in memory. It never loses anything that
//! was confirmed. But it reads its whole history at each start, and the file only ever grows.

use crate::crc::crc32c;
use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

pub struct Simple {
    file: File,
    /// The file is good up to here.
    end: u64,
    /// Saving has failed once. Nobody knows what's on the disk now.
    broken: bool,
    map: BTreeMap<Vec<u8>, Vec<u8>>,
}

/// The checksum, and the lengths of key and value
const HEADER: usize = 12;
/// Instead of the value's length: this key is gone.
const REMOVED: u32 = u32::MAX;

impl Simple {
    // ANCHOR: open
    pub fn open(path: &Path) -> io::Result<Simple> {
        let new = !path.exists();
        let file = File::options().read(true).write(true).create(true).truncate(false).open(path)?;
        if new {
            // The file's name belongs to the folder. If that isn't saved, the file may be gone after a power cut.
            let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            File::open(folder)?.sync_all()?;
        }
        let mut bytes = vec![0; file.metadata()?.len() as usize];
        file.read_exact_at(&mut bytes, 0)?;
        let (mut map, mut rest) = (BTreeMap::new(), &bytes[..]);
        // Up to the first record that isn't whole. That one was never confirmed.
        while let Some((key, value, behind)) = record(rest) {
            match value {
                Some(value) => map.insert(key.to_vec(), value.to_vec()),
                None => map.remove(key),
            };
            rest = behind;
        }
        let end = (bytes.len() - rest.len()) as u64;
        file.set_len(end)?;
        file.sync_all()?; // what we've found may only be in Linux's memory
        Ok(Simple { file, end, broken: false, map })
    }
    // ANCHOR_END: open

    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.map.get(key).map(|v| &v[..])
    }

    /// When it returns, the change is on the disk.
    pub fn set(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        self.append(key, Some(value))?;
        self.map.insert(key.to_vec(), value.to_vec());
        Ok(())
    }

    /// Was there something?
    pub fn remove(&mut self, key: &[u8]) -> io::Result<bool> {
        if !self.map.contains_key(key) {
            return Ok(false);
        }
        self.append(key, None)?;
        self.map.remove(key);
        Ok(true)
    }

    // ANCHOR: append
    fn append(&mut self, key: &[u8], value: Option<&[u8]>) -> io::Result<()> {
        if self.broken {
            return Err(io::Error::other("saving has failed before. Open it again"));
        }
        let length =
            |l: usize| u32::try_from(l).ok().filter(|l| *l != REMOVED).ok_or(io::ErrorKind::InvalidInput);
        let mut record = vec![0; 4];
        record.extend(length(key.len())?.to_le_bytes());
        record.extend(value.map_or(Ok(REMOVED), |v| length(v.len()))?.to_le_bytes());
        record.extend(key);
        record.extend(value.unwrap_or_default());
        let crc = crc32c(0, &record[4..]);
        record[..4].copy_from_slice(&crc.to_le_bytes());
        self.broken = true;
        self.file.write_all_at(&record, self.end)?;
        self.file.sync_data()?; // not confirmed before this
        self.broken = false;
        self.end += record.len() as u64;
        Ok(())
    }
    // ANCHOR_END: append
}

type Record<'a> = (&'a [u8], Option<&'a [u8]>, &'a [u8]);

/// The first record: key, value, and what's behind it. `None` if it isn't whole.
fn record(bytes: &[u8]) -> Option<Record<'_>> {
    let (header, rest) = bytes.split_at_checked(HEADER)?;
    let number = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    let (key, rest) = rest.split_at_checked(number(4) as usize)?;
    let (value, rest) = match number(8) {
        REMOVED => (None, rest),
        length => rest.split_at_checked(length as usize).map(|(v, rest)| (Some(v), rest))?,
    };
    (crc32c(0, &bytes[4..bytes.len() - rest.len()]) == number(0)).then_some((key, value, rest))
}
