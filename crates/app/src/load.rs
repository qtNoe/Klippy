//! Pictures and icons, loaded on a thread of their own and kept for as long as there is room.
use klippy_core::Content;
use klippy_platform as os;
use smooth_compose::Bitmap;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use crate::pic;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Want {
    /// No larger than this, in pixels.
    Picture(PathBuf, u32, u32),
    Icon(PathBuf, u32),
}

impl Want {
    /// Just large enough to fill a square of `px`, for a picture of this size.
    pub fn covering(path: PathBuf, (w, h): (u32, u32), px: f32) -> Option<Want> {
        let k = (px / w.min(h).max(1) as f32).min(1.0);
        // A long thin strip would not get any better by loading all of it.
        let side = |v: u32| (v as f32 * k).ceil().clamp(1.0, px * 6.0) as u32;
        (w > 0 && h > 0).then(|| Want::Picture(path, side(w), side(h)))
    }
    /// `fresh` is what the file will contain once it has been written.
    fn load(&self, fresh: Option<&Content>) -> Option<os::Pixels> {
        match self {
            Want::Picture(_, w, h) if fresh.is_some() => match fresh? {
                Content::Image { png, .. } => pic::decode(png, *w, *h).ok(),
                _ => None,
            },
            Want::Picture(p, w, h) => os::thumbnail(p, *w, *h).ok(),
            Want::Icon(p, size) => os::file_icon(p, *size).ok(),
        }
        .filter(|p| p.w > 0 && p.h > 0)
    }
}

pub struct Loaded {
    pub want: Want,
    pub got: Option<os::Pixels>,
}

/// More waiting than this means that somebody scrolled past; the oldest are forgotten.
const WAITING: usize = 32;
/// Bytes of pixels to keep.
const ROOM: usize = 6 << 20;

#[derive(Default)]
struct Queue {
    list: Mutex<VecDeque<(Want, Option<Arc<Content>>)>>,
    more: Condvar,
}

struct Kept {
    /// Nothing if it could not be loaded.
    b: Option<Rc<Bitmap>>,
    used: Cell<u64>,
}

pub struct Images {
    kept: RefCell<HashMap<Want, Kept>>,
    waiting: RefCell<HashSet<Want>>,
    /// Without a thread everything is loaded at once.
    queue: Option<Arc<Queue>>,
    clock: Cell<u64>,
}

impl Images {
    /// `done` is called on the loading thread.
    pub fn new(done: impl Fn(Loaded) + Send + 'static) -> Images {
        let queue = Arc::new(Queue::default());
        let q = queue.clone();
        let work = move || {
            let _com = crate::win::Com::new();
            loop {
                let mut list = q.list.lock().unwrap_or_else(|e| e.into_inner());
                // What was asked for last is what is on screen now.
                let (want, fresh) = loop {
                    match list.pop_back() {
                        Some(w) => break w,
                        None => list = q.more.wait(list).unwrap_or_else(|e| e.into_inner()),
                    }
                };
                drop(list);
                let got = want.load(fresh.as_deref());
                done(Loaded { want, got });
            }
        };
        let started = std::thread::Builder::new().name("images".into()).spawn(work).is_ok();
        Images { queue: started.then_some(queue), ..Self::blocking() }
    }
    pub fn blocking() -> Images {
        Images { kept: Default::default(), waiting: Default::default(), queue: None, clock: Cell::new(0) }
    }
    /// What there is; if there is nothing yet, it is on its way. `fresh` is asked for contents that are
    /// not in their file yet.
    pub fn get(&self, want: &Want, fresh: impl FnOnce() -> Option<Arc<Content>>) -> Option<Rc<Bitmap>> {
        self.clock.set(self.clock.get() + 1);
        if let Some(k) = self.kept.borrow().get(want) {
            k.used.set(self.clock.get());
            return k.b.clone();
        }
        let Some(q) = &self.queue else {
            self.arrived(Loaded { want: want.clone(), got: want.load(fresh().as_deref()) });
            return self.kept.borrow().get(want).and_then(|k| k.b.clone());
        };
        if self.waiting.borrow_mut().insert(want.clone()) {
            let mut list = q.list.lock().unwrap_or_else(|e| e.into_inner());
            list.push_back((want.clone(), fresh()));
            if list.len() > WAITING {
                if let Some((old, _)) = list.pop_front() {
                    self.waiting.borrow_mut().remove(&old);
                }
            }
            q.more.notify_one();
        }
        None
    }
    /// Known to be impossible to load.
    pub fn broken(&self, want: &Want) -> bool {
        self.kept.borrow().get(want).is_some_and(|k| k.b.is_none())
    }
    pub fn arrived(&self, l: Loaded) {
        self.waiting.borrow_mut().remove(&l.want);
        self.clock.set(self.clock.get() + 1);
        let b = l.got.map(|p| Bitmap::new(p.w, p.h, p.bgra));
        let mut kept = self.kept.borrow_mut();
        kept.insert(l.want, Kept { b, used: Cell::new(self.clock.get()) });
        let size = |k: &Kept| k.b.as_ref().map_or(0, |b| b.bgra.len());
        let mut total: usize = kept.values().map(size).sum();
        while total > ROOM && kept.len() > 1 {
            let Some(old) = kept.iter().min_by_key(|(_, k)| k.used.get()).map(|(w, _)| w.clone()) else { break };
            total -= kept.remove(&old).map_or(0, |k| size(&k));
        }
    }
    /// Keep only what is small, like the tiles of the list.
    pub fn trim(&self) {
        self.kept.borrow_mut().retain(|_, k| k.b.as_ref().is_none_or(|b| b.bgra.len() < 200 << 10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic(n: u32) -> Want {
        Want::Picture(format!("{n}.png").into(), 1000, 1000)
    }
    #[test]
    fn as_large_as_needed_and_no_larger() {
        let c = |size| Want::covering("a".into(), size, 60.0);
        assert_eq!(c((3840, 2160)), Some(Want::Picture("a".into(), 107, 60)));
        assert_eq!(c((30, 20)), Some(Want::Picture("a".into(), 30, 20)));
        assert_eq!(c((100_000, 60)), Some(Want::Picture("a".into(), 360, 60)));
        assert_eq!(c((0, 0)), None);
    }
    #[test]
    fn the_longest_unused_goes_first() {
        let i = Images::blocking();
        let pixels = || Some(os::Pixels { w: 1000, h: 500, bgra: vec![0; 2_000_000] });
        for n in 0..3 {
            i.arrived(Loaded { want: pic(n), got: pixels() });
        }
        assert!(i.get(&pic(0), || None).is_some());
        i.arrived(Loaded { want: pic(3), got: pixels() });
        let kept = i.kept.borrow();
        assert!(kept.contains_key(&pic(0)) && !kept.contains_key(&pic(1)) && kept.len() == 3);
    }
    #[test]
    fn what_cannot_be_loaded_is_not_tried_again() {
        let i = Images::blocking();
        i.arrived(Loaded { want: pic(1), got: None });
        assert!(i.broken(&pic(1)) && i.get(&pic(1), || None).is_none());
    }
}
