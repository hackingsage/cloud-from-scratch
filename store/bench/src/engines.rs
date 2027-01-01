//! The same few things, done by four stores. All of them wait for the disk at each commit.

use redb::{ReadableDatabase, ReadableTable, TableDefinition};
use rusqlite::{Connection, OptionalExtension};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use store::simple::Simple;
use store::{Options, Store, disk::Folder};

/// As much memory for pages as everything needs
const CACHE: usize = 400 << 20;

pub type Change = (Vec<u8>, Vec<u8>);

pub trait Engine: Sync {
    /// One transaction. When it returns, it's on the disk.
    fn write(&self, changes: &[Change]);
    /// One transaction that reads these keys, and hands each value to `see`.
    fn read(&self, keys: &[Vec<u8>], see: &mut dyn FnMut(Option<&[u8]>));
    /// All entries in order: how many?
    fn walk(&self, see: &mut dyn FnMut(&[u8], &[u8])) -> u64;
}

pub fn open(name: &str, folder: &Path) -> Box<dyn Engine> {
    match name {
        "ours" => {
            let options = Options { cache_pages: CACHE / 4096, ..Options::default() };
            Box::new(Ours(Store::open_with(&Folder::new(folder), "ours", options).unwrap()))
        }
        "simple" => Box::new(Mutex::new(Simple::open(&folder.join("simple")).unwrap())),
        "redb" => Box::new(Redb(
            redb::Database::builder().set_cache_size(CACHE).create(folder.join("redb")).unwrap(),
        )),
        "sqlite" => {
            let all = Sqlite(folder.join("sqlite"));
            all.with(|c| {
                c.execute(
                    "CREATE TABLE IF NOT EXISTS t (k BLOB PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID",
                    [],
                )
                .unwrap();
            });
            Box::new(all)
        }
        _ => panic!("ours, simple, redb or sqlite"),
    }
}

struct Ours(Store);

impl Engine for Ours {
    fn write(&self, changes: &[Change]) {
        let mut tx = self.0.write().unwrap();
        changes.iter().for_each(|(k, v)| _ = tx.set(k, v).unwrap());
        tx.commit().unwrap();
    }

    fn read(&self, keys: &[Vec<u8>], see: &mut dyn FnMut(Option<&[u8]>)) {
        let view = self.0.read().unwrap();
        keys.iter().for_each(|k| see(view.get(k).unwrap().as_deref()));
    }

    fn walk(&self, see: &mut dyn FnMut(&[u8], &[u8])) -> u64 {
        let view = self.0.read().unwrap();
        let all = view.range(..).map(Result::unwrap);
        all.map(|(k, v)| see(&k, &v)).count() as u64
    }
}

/// It knows no transactions, so each change is saved by itself.
impl Engine for Mutex<Simple> {
    fn write(&self, changes: &[Change]) {
        let mut s = self.lock().unwrap();
        changes.iter().for_each(|(k, v)| s.set(k, v).unwrap());
    }

    fn read(&self, keys: &[Vec<u8>], see: &mut dyn FnMut(Option<&[u8]>)) {
        let s = self.lock().unwrap();
        keys.iter().for_each(|k| see(s.get(k)));
    }

    fn walk(&self, _: &mut dyn FnMut(&[u8], &[u8])) -> u64 {
        unimplemented!()
    }
}

const TABLE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("t");

struct Redb(redb::Database);

impl Engine for Redb {
    fn write(&self, changes: &[Change]) {
        let tx = self.0.begin_write().unwrap();
        {
            let mut table = tx.open_table(TABLE).unwrap();
            changes.iter().for_each(|(k, v)| _ = table.insert(&k[..], &v[..]).unwrap());
        }
        tx.commit().unwrap();
    }

    fn read(&self, keys: &[Vec<u8>], see: &mut dyn FnMut(Option<&[u8]>)) {
        let table = self.0.begin_read().unwrap().open_table(TABLE).unwrap();
        keys.iter().for_each(|k| see(table.get(&k[..]).unwrap().as_ref().map(|v| v.value())));
    }

    fn walk(&self, see: &mut dyn FnMut(&[u8], &[u8])) -> u64 {
        let table = self.0.begin_read().unwrap().open_table(TABLE).unwrap();
        let all = table.iter().unwrap().map(Result::unwrap);
        all.map(|(k, v)| see(k.value(), v.value())).count() as u64
    }
}

/// Each thread has a connection of its own, as SQLite wants it.
struct Sqlite(PathBuf);

thread_local! {
    static CONNECTION: RefCell<Option<Connection>> = const { RefCell::new(None) };
}

impl Sqlite {
    fn with<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        CONNECTION.with_borrow_mut(|c| {
            f(c.get_or_insert_with(|| {
                let c = Connection::open(&self.0).unwrap();
                c.busy_timeout(std::time::Duration::from_secs(100)).unwrap();
                c.pragma_update(None, "journal_mode", "WAL").unwrap();
                c.pragma_update(None, "synchronous", "FULL").unwrap();
                c.pragma_update(None, "cache_size", -((CACHE >> 10) as i64)).unwrap();
                c
            }))
        })
    }
}

impl Engine for Sqlite {
    fn write(&self, changes: &[Change]) {
        self.with(|c| {
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            let mut set = c.prepare_cached("INSERT OR REPLACE INTO t VALUES (?1, ?2)").unwrap();
            changes.iter().for_each(|(k, v)| _ = set.execute((k, v)).unwrap());
            c.execute_batch("COMMIT").unwrap();
        })
    }

    fn read(&self, keys: &[Vec<u8>], see: &mut dyn FnMut(Option<&[u8]>)) {
        self.with(|c| {
            c.execute_batch("BEGIN").unwrap();
            let mut get = c.prepare_cached("SELECT v FROM t WHERE k = ?1").unwrap();
            for k in keys {
                let found = get.query_row([k], |row| {
                    see(Some(row.get_ref(0)?.as_blob()?));
                    Ok(())
                });
                if found.optional().unwrap().is_none() {
                    see(None);
                }
            }
            c.execute_batch("COMMIT").unwrap();
        })
    }

    fn walk(&self, see: &mut dyn FnMut(&[u8], &[u8])) -> u64 {
        self.with(|c| {
            let mut all = c.prepare_cached("SELECT k, v FROM t ORDER BY k").unwrap();
            let mut rows = all.query([]).unwrap();
            let mut count = 0;
            while let Some(row) = rows.next().unwrap() {
                see(row.get_ref(0).unwrap().as_blob().unwrap(), row.get_ref(1).unwrap().as_blob().unwrap());
                count += 1;
            }
            count
        })
    }
}
