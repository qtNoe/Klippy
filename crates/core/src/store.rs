//! The history on disk: `history.db`, `images/<id>.png` and the thread that writes both.
//!
//! An image file is complete before its row is committed and goes only after its row is gone. Whatever a crash
//! leaves behind is therefore a file without a row, and those are removed at the next start.
use crate::history::Result;
use crate::model::{Content, Item, ItemId, Kind};
use crate::search::SEARCH_CHARS;
use crate::text;
use rusqlite::{params, Connection, ErrorCode, OpenFlags, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCHEMA: i64 = 1;
const DB: &str = "history.db";
const IMAGES: &str = "images";
/// Exists after damage was noticed in the middle of work: the next start has to look at the whole database.
const SUSPECT: &str = "history.suspect";
/// How long to wait for somebody else who has the database locked, e.g. a backup program.
const BUSY: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 3_000 });
/// When writing failed for a reason that can pass (disk full, locked), try again after this time.
const RETRY: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 10_000 });
/// `ERROR_SHARING_VIOLATION`: a file cannot be deleted while somebody reads it, e.g. for its thumbnail.
const IN_USE: i32 = 32;
/// Unused pages kept for the next clips before the file is made smaller.
const SPARE_PAGES: i64 = 256;

/// `head` is what list and search need. The rest is in `bodies`, so that starting never reads large clips
/// and moving an item never rewrites them.
const CREATE: &str = "
    CREATE TABLE clips(
        id INTEGER PRIMARY KEY, kind INTEGER NOT NULL, at INTEGER NOT NULL, seq INTEGER NOT NULL, pinned INTEGER NOT NULL,
        source TEXT, hash INTEGER NOT NULL, count INTEGER NOT NULL, w INTEGER NOT NULL, h INTEGER NOT NULL,
        head TEXT NOT NULL, files BLOB) STRICT;
    CREATE TABLE bodies(id INTEGER PRIMARY KEY, tail TEXT NOT NULL, html BLOB, rtf BLOB) STRICT;";

pub(crate) struct Row {
    pub id: ItemId,
    pub kind: Kind,
    pub at: i64,
    pub seq: i64,
    pub pinned: bool,
    pub source: Option<String>,
    pub hash: u64,
    pub count: u32,
    pub size: (u32, u32),
    /// The first `SEARCH_CHARS` characters of a text, or the file names.
    pub head: String,
    pub path: Option<PathBuf>,
}

pub(crate) enum Job {
    Insert {
        row: Row,
        content: Arc<Content>,
    },
    /// Same text, other formatting.
    Format {
        id: ItemId,
        content: Arc<Content>,
    },
    Place {
        id: ItemId,
        at: i64,
        seq: i64,
        pinned: bool,
        source: Option<Arc<str>>,
    },
    Remove {
        ids: Vec<ItemId>,
        files: Vec<PathBuf>,
    },
    Flush(Sender<()>),
}

impl Job {
    /// The item it changes. A removal has none: nothing for its items is left in the queue before it.
    fn id(&self) -> Option<ItemId> {
        match self {
            Job::Insert { row, .. } => Some(row.id),
            Job::Format { id, .. } | Job::Place { id, .. } => Some(*id),
            Job::Remove { .. } | Job::Flush(_) => None,
        }
    }
}

#[derive(Default)]
struct Shared {
    /// Contents that are not on disk yet.
    pending: Mutex<HashMap<ItemId, Arc<Content>>>,
    /// For reading on the UI thread. The writer opens it at the start, because that takes milliseconds.
    reader: Mutex<Option<Connection>>,
    error: Mutex<Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Store {
    dir: PathBuf,
    shared: Arc<Shared>,
    jobs: Option<Sender<Job>>,
    writer: Option<JoinHandle<()>>,
}

impl Store {
    /// Also returns the highest number that is taken, be it only by something that is about to be cleared away.
    pub fn open(dir: &Path) -> Result<(Store, Vec<Row>, ItemId)> {
        fs::create_dir_all(dir)?;
        let (db, mut rows) = match open_db(dir) {
            Err(Failure::SetAside(why)) => {
                set_aside(dir, why)?;
                open_db(dir)
            }
            other => other,
        }
        .map_err(|e| match e {
            Failure::SetAside(why) => format!("history.db: {why}").into(),
            Failure::Other(e) => Box::<dyn std::error::Error + Send + Sync>::from(e),
        })?;
        if let Ok(minutes) = utc_offset(&db) {
            text::set_utc_offset(minutes);
        }

        let images = dir.join(IMAGES);
        fs::create_dir_all(&images)?;
        let mut files = our_files(&images)?;
        let last = rows.iter().map(|r| r.id).chain(files.iter().filter_map(|f| number(f))).max().unwrap_or(0);
        let mut lost = Vec::new();
        rows.retain_mut(|row| {
            if row.kind != Kind::Image {
                return true;
            }
            let path = image_path(dir, row.id);
            let there = files.remove(&path);
            if !there {
                lost.push(row.id);
            }
            row.path = Some(path);
            there
        });

        let shared = Arc::new(Shared::default());
        let (jobs, rx) = channel();
        if !lost.is_empty() || !files.is_empty() {
            let _ = jobs.send(Job::Remove { ids: lost, files: files.into_iter().collect() });
        }
        let writer = Writer { db, dir: dir.to_path_buf(), shared: shared.clone(), queue: Vec::new() };
        let writer = std::thread::Builder::new().name("klippy-store".into()).spawn(move || writer.run(rx))?;
        let store = Store { dir: dir.to_path_buf(), shared, jobs: Some(jobs), writer: Some(writer) };
        Ok((store, rows, last))
    }

    pub fn insert(&self, row: Row, content: Arc<Content>) {
        lock(&self.shared.pending).insert(row.id, content.clone());
        self.send(Job::Insert { row, content });
    }

    pub fn format(&self, id: ItemId, content: Arc<Content>) {
        lock(&self.shared.pending).insert(id, content.clone());
        self.send(Job::Format { id, content });
    }

    pub fn place(&self, item: &Item, seq: i64) {
        self.send(Job::Place { id: item.id, at: item.at, seq, pinned: item.pinned, source: item.source.clone() });
    }

    pub fn remove(&self, gone: &[Item]) {
        if gone.is_empty() {
            return;
        }
        let ids: Vec<ItemId> = gone.iter().map(|i| i.id).collect();
        {
            let mut pending = lock(&self.shared.pending);
            ids.iter().for_each(|id| drop(pending.remove(id)));
        }
        let files = gone.iter().filter(|i| i.kind == Kind::Image).filter_map(|i| i.path.clone()).collect();
        self.send(Job::Remove { ids, files });
    }

    fn send(&self, job: Job) {
        // Fails only if the writer died. The list keeps working from memory then.
        let _ = self.jobs.as_ref().map(|jobs| jobs.send(job));
    }

    pub fn flush(&self) {
        let (done, wait) = channel();
        self.send(Job::Flush(done));
        let _ = wait.recv();
    }

    pub fn last_error(&self) -> Option<String> {
        lock(&self.shared.error).clone()
    }

    pub fn pending(&self, id: ItemId) -> Option<Arc<Content>> {
        lock(&self.shared.pending).get(&id).cloned()
    }

    pub fn image_path(&self, id: ItemId) -> PathBuf {
        image_path(&self.dir, id)
    }

    pub fn refresh_utc_offset(&self) {
        if let Ok(minutes) = self.read(utc_offset) {
            text::set_utc_offset(minutes);
        }
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        let mut reader = lock(&self.shared.reader);
        if reader.is_none() {
            *reader = Some(open_reader(&self.dir)?);
        }
        let Some(db) = reader.as_ref() else { return Err("no database".into()) };
        Ok(f(db).inspect_err(|e| note_damage(&self.dir, e))?)
    }

    pub fn content(&self, item: &Item) -> Result<Content> {
        // The writer commits first and takes it out of `pending` afterwards, so it is always in one of the two.
        if let Some(content) = self.pending(item.id) {
            return Ok(Content::clone(&content));
        }
        match item.kind {
            Kind::Image => {
                let png = fs::read(self.image_path(item.id))?;
                Ok(Content::Image { png, w: item.size.0, h: item.size.1 })
            }
            Kind::Files => {
                let sql = "SELECT files FROM clips WHERE id = ?1";
                let blob: Vec<u8> = self.read(|db| db.prepare_cached(sql)?.query_row([item.id], |r| r.get(0)))?;
                Ok(Content::Files(unpack_paths(&blob)))
            }
            Kind::Text | Kind::Link | Kind::Color | Kind::Code => {
                let sql = "SELECT head, tail, html, rtf FROM clips LEFT JOIN bodies USING(id) WHERE clips.id = ?1";
                self.read(|db| {
                    db.prepare_cached(sql)?.query_row([item.id], |r| {
                        let mut text: String = r.get(0)?;
                        text += r.get_ref(1)?.as_str_or_null()?.unwrap_or_default();
                        Ok(Content::Text { text, html: r.get(2)?, rtf: r.get(3)? })
                    })
                })
            }
        }
    }
}

impl Drop for Store {
    /// Everything is on disk afterwards.
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

// --- Opening ---

enum Failure {
    /// Not usable, but not to be lost either: `damaged` or `newer`.
    SetAside(&'static str),
    Other(rusqlite::Error),
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Self {
        use ErrorCode::*;
        let code = match &e {
            rusqlite::Error::SqlInputError { error, .. } => Some(error.code),
            e => e.sqlite_error_code(),
        };
        match code {
            // `Unknown` is SQLite's general error: a table or column that should be there is not.
            Some(DatabaseCorrupt | NotADatabase | Unknown) => Failure::SetAside("damaged"),
            Some(_) => Failure::Other(e),
            // A value of the wrong type.
            None => Failure::SetAside("damaged"),
        }
    }
}

fn open_reader(dir: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(dir.join(DB), flags)?;
    db.busy_timeout(BUSY)?;
    db.execute_batch("PRAGMA cache_size = -256;")?;
    Ok(db)
}

fn note_damage(dir: &Path, e: &rusqlite::Error) {
    if e.sqlite_error_code() == Some(ErrorCode::DatabaseCorrupt) {
        let _ = fs::write(dir.join(SUSPECT), "");
    }
}

fn open_db(dir: &Path) -> std::result::Result<(Connection, Vec<Row>), Failure> {
    let path = dir.join(DB);
    let wal = dir.join(format!("{DB}-wal"));
    // Looking at everything takes about a millisecond per megabyte, so only when there is a reason.
    let suspect = fs::metadata(wal).is_ok_and(|m| m.len() > 0) || dir.join(SUSPECT).exists();
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(path, flags)?;
    db.busy_timeout(BUSY)?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let tables: i64 = db.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
    let new = version == 0 && tables == 0;
    if version > SCHEMA {
        return Err(Failure::SetAside("newer"));
    }
    if version == 0 && !new {
        return Err(Failure::SetAside("damaged"));
    }
    if new {
        // Has to come before anything is written.
        db.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
    }
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA secure_delete = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -512;
         PRAGMA journal_size_limit = 1048576;",
    )?;
    if new {
        db.execute_batch(&format!("BEGIN IMMEDIATE; {CREATE} PRAGMA user_version = {SCHEMA}; COMMIT;"))?;
    }
    if suspect {
        let result: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if result != "ok" {
            return Err(Failure::SetAside("damaged"));
        }
        let _ = fs::remove_file(dir.join(SUSPECT));
    }
    let rows = load(&db)?;
    Ok((db, rows))
}

fn load(db: &Connection) -> rusqlite::Result<Vec<Row>> {
    let mut q = db.prepare("SELECT id, kind, at, seq, pinned, source, hash, count, w, h, head, files FROM clips")?;
    let rows = q.query_map([], |r| {
        let files = r.get_ref(11)?.as_blob_or_null()?;
        Ok(Row {
            id: r.get(0)?,
            kind: kind_of(r.get(1)?),
            at: r.get(2)?,
            seq: r.get(3)?,
            pinned: r.get(4)?,
            source: r.get(5)?,
            hash: r.get::<_, i64>(6)? as u64,
            count: r.get(7)?,
            size: (r.get(8)?, r.get(9)?),
            head: r.get(10)?,
            path: files.and_then(|blob| unpack_paths(blob).into_iter().next()),
        })
    })?;
    rows.collect()
}

fn utc_offset(db: &Connection) -> rusqlite::Result<i32> {
    let sql = "SELECT (strftime('%s', 'now', 'localtime') - strftime('%s', 'now')) / 60";
    db.prepare_cached(sql)?.query_row([], |r| r.get(0))
}

/// Renames database and images, so that both can still be rescued by hand: `history.damaged-20261226-173302.db`.
fn set_aside(dir: &Path, why: &str) -> io::Result<()> {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let (y, m, d) = text::date(seconds.div_euclid(86_400));
    let s = seconds.rem_euclid(86_400);
    let stamp = format!("{why}-{y:04}{m:02}{d:02}-{:02}{:02}{:02}", s / 3600, s / 60 % 60, s % 60);
    let name = (1..)
        .map(|n| if n == 1 { stamp.clone() } else { format!("{stamp}-{n}") })
        .find(|name| !dir.join(format!("history.{name}.db")).exists() && !dir.join(format!("{IMAGES}.{name}")).exists())
        .unwrap_or(stamp);
    // The database goes last: if one of the others cannot be moved, the next start tries again.
    let moves = [
        (IMAGES.to_string(), format!("{IMAGES}.{name}")),
        (format!("{DB}-wal"), format!("history.{name}.db-wal")),
        (format!("{DB}-shm"), format!("history.{name}.db-shm")),
        (DB.to_string(), format!("history.{name}.db")),
    ];
    for (from, to) in moves {
        match fs::rename(dir.join(from), dir.join(to)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Only names this program gives; anything else in the folder is none of our business.
fn our_files(images: &Path) -> io::Result<HashSet<PathBuf>> {
    let mut found = HashSet::new();
    for entry in fs::read_dir(images)? {
        let path = entry?.path();
        let ours = path.extension().is_some_and(|e| e == "png" || e == "tmp");
        if ours && number(&path).is_some() {
            found.insert(path);
        }
    }
    Ok(found)
}

fn number(image: &Path) -> Option<ItemId> {
    image.file_stem()?.to_str()?.parse().ok()
}

fn image_path(dir: &Path, id: ItemId) -> PathBuf {
    dir.join(IMAGES).join(format!("{id}.png"))
}

// --- Writing ---

struct Writer {
    db: Connection,
    dir: PathBuf,
    shared: Arc<Shared>,
    /// Not written yet, in order. Stays filled only while writing fails for a passing reason.
    queue: Vec<Job>,
}

enum WriteError {
    /// Somebody else has the database, so nothing gets through. Noticing it takes as long as `BUSY`.
    Locked(String),
    /// Disk full and the like. Something smaller may still fit.
    Passing(String),
    Permanent(String),
}

impl From<io::Error> for WriteError {
    fn from(e: io::Error) -> Self {
        WriteError::Passing(e.to_string())
    }
}

impl From<rusqlite::Error> for WriteError {
    fn from(e: rusqlite::Error) -> Self {
        use ErrorCode::*;
        let passing = matches!(
            e.sqlite_error_code(),
            Some(OutOfMemory | ReadOnly | SystemIoFailure | DiskFull | CannotOpen | PermissionDenied)
        );
        if matches!(e.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked)) {
            WriteError::Locked(e.to_string())
        } else if passing {
            WriteError::Passing(e.to_string())
        } else {
            WriteError::Permanent(e.to_string())
        }
    }
}

impl Writer {
    fn run(mut self, jobs: Receiver<Job>) {
        {
            let mut reader = lock(&self.shared.reader);
            if reader.is_none() {
                *reader = open_reader(&self.dir).ok();
            }
        }
        let mut open = true;
        while open {
            let first = if self.queue.is_empty() {
                jobs.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                jobs.recv_timeout(RETRY)
            };
            open = !matches!(first, Err(RecvTimeoutError::Disconnected));
            let mut waiting = Vec::new();
            for job in first.into_iter().chain(jobs.try_iter()) {
                match job {
                    Job::Flush(done) => waiting.push(done),
                    job => self.queue.push(job),
                }
            }
            self.write_queue();
            for done in waiting {
                let _ = done.send(());
            }
        }
        // Whoever closes last folds the log into the database, and a reader cannot.
        lock(&self.shared.reader).take();
    }

    fn write_queue(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let mut jobs = std::mem::take(&mut self.queue);
        forget_removed(&mut jobs);
        let mut error = None;
        match self.write(&jobs) {
            Ok(()) => {}
            Err(WriteError::Locked(e)) => {
                error = Some(e);
                self.queue = jobs;
            }
            // One by one, so that one that cannot be written, now or ever, holds no others up.
            Err(_) => {
                let mut jobs = jobs.into_iter();
                while let Some(job) = jobs.next() {
                    // Except those for the same item: they come after it.
                    if job.id().is_some_and(|id| self.queue.iter().any(|waiting| waiting.id() == Some(id))) {
                        self.queue.push(job);
                        continue;
                    }
                    match self.write(std::slice::from_ref(&job)) {
                        Ok(()) => {}
                        Err(WriteError::Permanent(e)) => error = Some(e),
                        Err(WriteError::Passing(e)) => {
                            error = Some(e);
                            self.queue.push(job);
                        }
                        Err(WriteError::Locked(e)) => {
                            error = Some(e);
                            self.queue.push(job);
                            self.queue.extend(jobs);
                            break;
                        }
                    }
                }
            }
        }
        *lock(&self.shared.error) = error;
    }

    /// All of them or, on an error, none.
    fn write(&mut self, jobs: &[Job]) -> std::result::Result<(), WriteError> {
        for job in jobs {
            if let Job::Insert { row, content } = job {
                if let Content::Image { png, .. } = &**content {
                    write_image(&self.dir, row.id, png)?;
                }
            }
        }
        let tx = self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for job in jobs {
            write_row(&tx, job).inspect_err(|e| note_damage(&self.dir, e))?;
        }
        tx.commit()?;

        let mut pending = lock(&self.shared.pending);
        for job in jobs {
            if let Job::Insert { row: Row { id, .. }, content } | Job::Format { id, content } = job {
                // A newer version may be waiting under the same id.
                if pending.get(id).is_some_and(|p| Arc::ptr_eq(p, content)) {
                    pending.remove(id);
                }
            }
        }
        drop(pending);

        let mut removed = false;
        let mut in_use = Vec::new();
        for job in jobs {
            if let Job::Remove { files, .. } = job {
                removed = true;
                in_use.extend(files.iter().filter(|f| fs::remove_file(f).is_err_and(|e| e.raw_os_error() == Some(IN_USE))).cloned());
            }
        }
        if removed {
            self.wipe();
        }
        // Tried again like everything else that could not be done yet, and at the latest at the next start.
        if !in_use.is_empty() {
            self.queue.push(Job::Remove { ids: Vec::new(), files: in_use });
        }
        Ok(())
    }

    /// `secure_delete` has blanked the rows in the database, but the log still holds them until it is cut off.
    fn wipe(&self) {
        let shrink = || -> rusqlite::Result<()> {
            let free: i64 = self.db.query_row("PRAGMA freelist_count", [], |r| r.get(0))?;
            if free > SPARE_PAGES {
                // Frees one page per row it returns, so it has to be read to the end.
                let mut q = self.db.prepare("PRAGMA incremental_vacuum")?;
                let mut rows = q.query([])?;
                while rows.next()?.is_some() {}
            }
            Ok(())
        };
        // Neither is worth an error: the next removal does it again, and so does closing.
        let _ = shrink();
        let _ = self.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).optional();
    }
}

/// What is removed before it was written never gets to the disk. It could also keep its own removal waiting.
fn forget_removed(jobs: &mut Vec<Job>) {
    let mut gone = HashSet::new();
    jobs.reverse();
    jobs.retain(|job| {
        if let Job::Remove { ids, .. } = job {
            gone.extend(ids.iter().copied());
        }
        job.id().is_none_or(|id| !gone.contains(&id))
    });
    jobs.reverse();
}

fn write_row(db: &Connection, job: &Job) -> rusqlite::Result<()> {
    match job {
        Job::Insert { row, content } => {
            let files = if let Content::Files(paths) = &**content { Some(pack_paths(paths)) } else { None };
            let values = params![
                row.id,
                kind_number(row.kind),
                row.at,
                row.seq,
                row.pinned,
                row.source,
                row.hash as i64,
                row.count,
                row.size.0,
                row.size.1,
                row.head,
                files
            ];
            let sql = "INSERT INTO clips(id, kind, at, seq, pinned, source, hash, count, w, h, head, files)
                       VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
            db.prepare_cached(sql)?.execute(values)?;
            write_body(db, row.id, content)?;
        }
        Job::Format { id, content } => write_body(db, *id, content)?,
        Job::Place { id, at, seq, pinned, source } => {
            db.prepare_cached("UPDATE clips SET at = ?2, seq = ?3, pinned = ?4, source = ?5 WHERE id = ?1")?.execute(params![
                id,
                at,
                seq,
                pinned,
                source.as_deref()
            ])?;
        }
        Job::Remove { ids, .. } => {
            for id in ids {
                db.prepare_cached("DELETE FROM clips WHERE id = ?1")?.execute([id])?;
                db.prepare_cached("DELETE FROM bodies WHERE id = ?1")?.execute([id])?;
            }
        }
        Job::Flush(_) => {}
    }
    Ok(())
}

fn write_body(db: &Connection, id: ItemId, content: &Content) -> rusqlite::Result<()> {
    let Content::Text { text, html, rtf } = content else { return Ok(()) };
    let tail = &text[first_chars(text, SEARCH_CHARS).len()..];
    if tail.is_empty() && html.is_none() && rtf.is_none() {
        db.prepare_cached("DELETE FROM bodies WHERE id = ?1")?.execute([id])?;
    } else {
        db.prepare_cached("INSERT OR REPLACE INTO bodies(id, tail, html, rtf) VALUES(?1, ?2, ?3, ?4)")?
            .execute(params![id, tail, html, rtf])?;
    }
    Ok(())
}

fn write_image(dir: &Path, id: ItemId, png: &[u8]) -> io::Result<()> {
    let path = image_path(dir, id);
    let tmp = path.with_extension("tmp");
    let write = || {
        let mut file = match fs::File::create(&tmp) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(dir.join(IMAGES))?;
                fs::File::create(&tmp)?
            }
            other => other?,
        };
        file.write_all(png)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    };
    // Half a picture would take up what is left of a full disk.
    write().inspect_err(|_| drop(fs::remove_file(&tmp)))
}

// --- Values ---

/// Never cuts inside a character.
pub(crate) fn first_chars(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    &s[..s.char_indices().nth(n).map_or(s.len(), |(at, _)| at)]
}

const KINDS: [Kind; 6] = [Kind::Text, Kind::Link, Kind::Color, Kind::Code, Kind::Image, Kind::Files];

fn kind_number(kind: Kind) -> i64 {
    KINDS.iter().position(|k| *k == kind).unwrap_or(0) as i64
}

fn kind_of(number: i64) -> Kind {
    usize::try_from(number).ok().and_then(|n| KINDS.get(n)).copied().unwrap_or(Kind::Text)
}

/// Paths separated by NUL, which no path contains. On Windows as UTF-16, because names need not be valid Unicode.
#[cfg(windows)]
pub(crate) fn pack_paths(paths: &[PathBuf]) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    let units = paths.iter().enumerate().flat_map(|(i, p)| (i > 0).then_some(0).into_iter().chain(p.as_os_str().encode_wide()));
    units.flat_map(u16::to_le_bytes).collect()
}

#[cfg(windows)]
fn unpack_paths(blob: &[u8]) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let units: Vec<u16> = blob.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    units.split(|u| *u == 0).map(|path| std::ffi::OsString::from_wide(path).into()).collect()
}

#[cfg(not(windows))]
pub(crate) fn pack_paths(paths: &[PathBuf]) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    paths.iter().map(|p| p.as_os_str().as_bytes()).collect::<Vec<_>>().join(&0)
}

#[cfg(not(windows))]
fn unpack_paths(blob: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    blob.split(|b| *b == 0).map(|path| std::ffi::OsString::from_vec(path.to_vec()).into()).collect()
}
