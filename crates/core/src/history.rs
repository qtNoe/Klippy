//! The list of what was copied. Lives on the UI thread; every write to disk happens on its own thread.
use crate::classify::classify;
use crate::model::*;
use crate::search::{Haystack, Query, SEARCH_CHARS};
use crate::store::{first_chars, pack_paths, Row, Store};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const PREVIEW_CHARS: usize = 2_000;
const DAY_MS: i64 = 86_400_000;

pub struct History {
    items: Vec<Item>,
    /// What only this module needs to know about `items`, in the same order.
    extras: Vec<Extra>,
    limits: Limits,
    /// Grows with everything that moves to the top; decides among pinned ones and at equal times.
    seq: i64,
    next_id: ItemId,
    sources: HashSet<Arc<str>>,
    store: Store,
}

struct Extra {
    seq: i64,
    hash: u64,
    hay: Haystack,
}

impl History {
    /// Opens or creates the database in `dir`. A damaged one is set aside, never deleted.
    /// The same goes for one written by a newer version.
    pub fn open(dir: &Path, limits: Limits) -> Result<History> {
        let (store, mut rows, last_id) = Store::open(dir)?;
        rows.sort_unstable_by_key(|r| Reverse((r.pinned, if r.pinned { r.seq } else { r.at }, r.seq)));
        let mut history = History {
            items: Vec::with_capacity(rows.len()),
            extras: Vec::with_capacity(rows.len()),
            limits,
            seq: rows.iter().map(|r| r.seq).max().unwrap_or(0),
            next_id: last_id + 1,
            sources: HashSet::new(),
            store,
        };
        for row in &rows {
            let (item, extra) = history.entry(row);
            history.items.push(item);
            history.extras.push(extra);
        }
        history.drop_surplus();
        Ok(history)
    }

    /// Pinned ones first (most recently pinned on top), then by time, newest first.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn get(&self, id: ItemId) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Returns the new or, if the same thing is known already, the existing item moved to the top.
    /// `None` for what is not worth keeping: nothing, only white space, or older than everything the limit leaves room for.
    pub fn add(&mut self, c: Capture) -> Option<ItemId> {
        let Capture { at, source, content } = c;
        let Facts { kind, head, count, size } = Facts::of(&content)?;
        let hash = content_hash(&content);
        if let Some((i, known)) = self.find(hash, &content) {
            let id = self.items[i].id;
            if known != content {
                self.store.format(id, Arc::new(content));
            }
            if let Some(source) = source {
                self.items[i].source = Some(self.shared_source(&source));
            }
            self.move_up(i, at);
            return Some(id);
        }
        // If the newest is from the future, the clock was set back since. What is copied now still belongs on top.
        let newest = self.items.get(self.pinned()).map(|n| n.at).filter(|newest| *newest > unix_ms());
        let at = newest.map_or(at, |newest| newest.max(at));
        let id = self.next_id;
        self.next_id += 1;
        self.seq += 1;
        let path = match &content {
            Content::Text { .. } => None,
            Content::Image { .. } => Some(self.store.image_path(id)),
            Content::Files(paths) => paths.first().cloned(),
        };
        let row = Row { id, kind, at, seq: self.seq, pinned: false, source, hash, count, size, head, path };
        let (item, extra) = self.entry(&row);
        self.put(item, extra);
        self.store.insert(row, Arc::new(content));
        self.drop_surplus();
        self.get(id).map(|i| i.id)
    }

    /// Indices into `items()`, in display order. Empty query: all that pass the filter.
    ///
    /// With a query the best come first: title begins with it, a word begins with it, somewhere inside a word,
    /// only the source program; equally good ones as in `items()`. Looks at the first `SEARCH_CHARS` characters.
    pub fn search(&self, query: &str, filter: Filter) -> Vec<u32> {
        let query = Query::new(query);
        let candidates = self.items.iter().zip(&self.extras).zip(0u32..).filter(|((item, _), _)| passes(item.kind, filter));
        if query.is_empty() {
            return candidates.map(|(_, i)| i).collect();
        }
        let mut found: Vec<(u32, u32)> =
            candidates.filter_map(|((item, extra), i)| Some((query.rank(&extra.hay, item.source.as_deref())?, i))).collect();
        found.sort_unstable();
        found.into_iter().map(|(_, i)| i).collect()
    }

    pub fn content(&self, id: ItemId) -> Result<Content> {
        self.store.content(self.get(id).ok_or("no such item")?)
    }

    /// The content while it is still on its way to the disk, shared instead of copied.
    /// The file at `Item::path` of a fresh image does not exist yet; take this for the thumbnail and open the file if it is `None`.
    pub fn pending(&self, id: ItemId) -> Option<Arc<Content>> {
        self.store.pending(id)
    }

    /// Used again: move to the top of its group.
    pub fn touch(&mut self, id: ItemId, at: i64) {
        if let Some(i) = self.index(id) {
            self.move_up(i, at);
        }
    }

    /// Unpinned, an item goes back to its place in time, and the limits apply to it again.
    pub fn pin(&mut self, id: ItemId, on: bool) {
        let Some(i) = self.index(id).filter(|&i| self.items[i].pinned != on) else { return };
        let (mut item, mut extra) = (self.items.remove(i), self.extras.remove(i));
        item.pinned = on;
        if on {
            self.seq += 1;
            extra.seq = self.seq;
        }
        self.store.place(&item, extra.seq);
        self.put(item, extra);
    }

    pub fn remove(&mut self, id: ItemId) {
        if let Some(i) = self.index(id) {
            self.extras.remove(i);
            self.store.remove(&[self.items.remove(i)]);
        }
    }

    /// Everything that is not pinned.
    pub fn clear(&mut self) {
        self.truncate(self.pinned());
    }

    /// Takes effect with the next `prune` or `add`.
    pub fn set_limits(&mut self, l: Limits) {
        self.limits = l;
    }

    /// Drop what is over the limits. Cheap; call it now and then.
    pub fn prune(&mut self, now: i64) {
        let oldest = now.saturating_sub(i64::from(self.limits.days) * DAY_MS);
        let pinned = self.pinned();
        self.truncate(pinned + self.items[pinned..].partition_point(|i| i.at >= oldest));
        self.drop_surplus();
        self.store.refresh_utc_offset();
    }

    /// Wait until everything is on disk.
    pub fn flush(&self) {
        self.store.flush();
    }

    /// Why the last write failed; `None` when all is well. It is tried again on its own.
    pub fn last_error(&self) -> Option<String> {
        self.store.last_error()
    }

    fn index(&self, id: ItemId) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    fn pinned(&self) -> usize {
        self.items.partition_point(|i| i.pinned)
    }

    fn drop_surplus(&mut self) {
        self.truncate(self.pinned().saturating_add(self.limits.items));
    }

    fn truncate(&mut self, len: usize) {
        if len < self.items.len() {
            self.extras.truncate(len);
            self.store.remove(&self.items.split_off(len));
        }
    }

    fn shared_source(&mut self, name: &str) -> Arc<str> {
        if let Some(known) = self.sources.get(name) {
            return known.clone();
        }
        let new: Arc<str> = name.into();
        self.sources.insert(new.clone());
        new
    }

    fn entry(&mut self, row: &Row) -> (Item, Extra) {
        let item = Item {
            id: row.id,
            kind: row.kind,
            at: row.at,
            pinned: row.pinned,
            source: row.source.as_deref().map(|s| self.shared_source(s)),
            preview: first_chars(&row.head, PREVIEW_CHARS).into(),
            count: row.count,
            size: row.size,
            path: row.path.clone(),
        };
        (item, Extra { seq: row.seq, hash: row.hash, hay: Haystack::new(&row.head) })
    }

    /// The item with the same content, whatever its formatting, and that content.
    fn find(&self, hash: u64, content: &Content) -> Option<(usize, Content)> {
        let same_hash = self.extras.iter().enumerate().filter(|(_, e)| e.hash == hash);
        same_hash.filter_map(|(i, _)| Some((i, self.store.content(&self.items[i]).ok()?))).find(|(_, known)| {
            match (known, content) {
                (Content::Text { text: a, .. }, Content::Text { text: b, .. }) => a == b,
                (a, b) => a == b,
            }
        })
    }

    fn move_up(&mut self, i: usize, at: i64) {
        let (mut item, mut extra) = (self.items.remove(i), self.extras.remove(i));
        // To the top even if the clock was set back in between.
        let newest = self.items.get(self.pinned()).filter(|_| !item.pinned);
        item.at = newest.map_or(at, |n| n.at.max(at));
        self.seq += 1;
        extra.seq = self.seq;
        self.store.place(&item, extra.seq);
        self.put(item, extra);
    }

    fn put(&mut self, item: Item, extra: Extra) {
        let pinned = self.pinned();
        let group = if item.pinned { 0..pinned } else { pinned..self.items.len() };
        let time = |item: &Item| if item.pinned { 0 } else { item.at };
        let end = group.end;
        let i = group.into_iter().find(|&i| (time(&self.items[i]), self.extras[i].seq) < (time(&item), extra.seq)).unwrap_or(end);
        self.items.insert(i, item);
        self.extras.insert(i, extra);
    }
}

fn unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

fn passes(kind: Kind, filter: Filter) -> bool {
    match filter {
        Filter::All => true,
        Filter::Text => matches!(kind, Kind::Text | Kind::Code | Kind::Color),
        Filter::Links => kind == Kind::Link,
        Filter::Images => kind == Kind::Image,
        Filter::Files => kind == Kind::Files,
    }
}

/// What the list shows of a content.
struct Facts {
    kind: Kind,
    head: String,
    count: u32,
    size: (u32, u32),
}

impl Facts {
    fn of(content: &Content) -> Option<Facts> {
        match content {
            Content::Text { text, .. } if !text.trim().is_empty() => Some(Facts {
                kind: classify(text),
                head: first_chars(text, SEARCH_CHARS).to_string(),
                count: u32::try_from(text.chars().count()).unwrap_or(u32::MAX),
                size: (0, 0),
            }),
            Content::Image { png, w, h } if !png.is_empty() => {
                Some(Facts { kind: Kind::Image, head: String::new(), count: 0, size: (*w, *h) })
            }
            Content::Files(paths) if !paths.is_empty() => {
                let names = paths.iter().take(SEARCH_CHARS).map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy());
                let names = names.collect::<Vec<_>>().join("\n");
                Some(Facts {
                    kind: Kind::Files,
                    head: first_chars(&names, SEARCH_CHARS).to_string(),
                    count: u32::try_from(paths.len()).unwrap_or(u32::MAX),
                    size: (0, 0),
                })
            }
            _ => None,
        }
    }
}

/// Only narrows the search for duplicates down, equal hashes are compared. Stored, so it must never change.
fn content_hash(content: &Content) -> u64 {
    match content {
        Content::Text { text, .. } => hash(1, text.as_bytes()),
        Content::Image { png, .. } => hash(2, png),
        Content::Files(paths) => hash(3, &pack_paths(paths)),
    }
}

/// Eight bytes at a time: 32 MB of image must not hold up the UI thread.
fn hash(kind: u64, bytes: &[u8]) -> u64 {
    let mix = |h: u64, n: u64| {
        let h = (h ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h ^ (h >> 32)
    };
    let mut chunks = bytes.chunks_exact(8);
    let h =
        chunks.by_ref().fold(mix(kind, bytes.len() as u64), |h, c| mix(h, u64::from_le_bytes(c.try_into().unwrap_or_default())));
    let mut last = [0; 8];
    last[..chunks.remainder().len()].copy_from_slice(chunks.remainder());
    mix(h, u64::from_le_bytes(last))
}

#[cfg(test)]
mod tests;
