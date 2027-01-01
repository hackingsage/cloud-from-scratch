//! The only way to files. So a test can put a disk of its own here, and cut its power.

use std::fs::{self, TryLockError};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ANCHOR: disk
pub trait File: Send + Sync {
    /// How many bytes it was. Less than asked for only at the end of the file.
    fn read_at(&self, space: &mut [u8], at: u64) -> io::Result<usize>;
    /// Linux has it now. The disk may get it some time later, in parts, and in any order.
    fn write_at(&self, data: &[u8], at: u64) -> io::Result<()>;
    /// Waits until the disk has everything that was written before. After an error, nobody knows what it has.
    fn save(&self) -> io::Result<()>;
    fn length(&self) -> io::Result<u64>;
    /// Makes the file so long.
    fn cut(&self, length: u64) -> io::Result<()>;
}

pub trait Disk {
    /// Creates it if it isn't there. `WouldBlock`: somebody else has it.
    fn open(&self, name: &str) -> io::Result<Arc<dyn File>>;
    /// A file's name belongs to its folder. Until that is saved, a new file may be gone after a power cut.
    fn save_folder(&self) -> io::Result<()>;
}
// ANCHOR_END: disk

/// Real files in a real folder
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(path: &Path) -> Folder {
        Folder(path.into())
    }
}

impl Disk for Folder {
    fn open(&self, name: &str) -> io::Result<Arc<dyn File>> {
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.join(name))?;
        // Until the file is closed. Linux takes care of that, even if the program is killed.
        match file.try_lock() {
            Ok(()) => Ok(Arc::new(file)),
            Err(TryLockError::WouldBlock) => Err(io::ErrorKind::WouldBlock.into()),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    fn save_folder(&self) -> io::Result<()> {
        fs::File::open(&self.0)?.sync_all()
    }
}

impl File for fs::File {
    fn read_at(&self, space: &mut [u8], at: u64) -> io::Result<usize> {
        let mut done = 0;
        while done < space.len() {
            match FileExt::read_at(self, &mut space[done..], at + done as u64) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(done)
    }

    fn write_at(&self, data: &[u8], at: u64) -> io::Result<()> {
        self.write_all_at(data, at)
    }

    fn save(&self) -> io::Result<()> {
        self.sync_data() // the length too, if it has changed, but not the time of the last change
    }

    fn length(&self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }

    fn cut(&self, length: u64) -> io::Result<()> {
        self.set_len(length)
    }
}
