// SPDX-License-Identifier: GPL-3.0-or-later

//! What a presentation space keeps of its segments (ADR-0250): the
//! segments with their elements, their names, the chain, the segment that
//! is open and the drawing mode. The calls are `pm_segment.rs`'s.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::constants::*;
use super::pm_element::Element;
use super::pm_xform::MatrixLf;

/// Most segments one presentation space holds (*GpiOpenSegment*).
pub const MAX_SEGMENTS: usize = 16_378;
/// Most bytes the elements of one presentation space hold (Warpine's
/// bound; a `GpiDrawBits` holds its bits).
pub const MAX_KEPT_BYTES: usize = 64 << 20;
/// Most bytes the elements of all its presentation spaces hold in a
/// process (Warpine's bound).
pub const MAX_PROCESS_KEPT_BYTES: usize = 256 << 20;

/// What every [`KeptBytes`] of this process counts.
#[cfg(not(test))]
static PROCESS_KEPT: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
thread_local! {
    /// Under test, each test's thread counts on its own: unit tests run
    /// side by side in one process, and one filling the process's bound
    /// (`the_process_bound_is_shared_and_given_back`) made the others'
    /// kept operations refused.
    static PROCESS_KEPT: AtomicUsize = const { AtomicUsize::new(0) };
}

/// `f` over the process's count ([`PROCESS_KEPT`]).
fn process_kept<R>(f: impl FnOnce(&AtomicUsize) -> R) -> R {
    #[cfg(not(test))]
    { f(&PROCESS_KEPT) }
    #[cfg(test)]
    { PROCESS_KEPT.with(f) }
}

/// A presentation space's share of [`MAX_PROCESS_KEPT_BYTES`], given back
/// when it goes.
#[derive(Debug, Default)]
pub struct KeptBytes(usize);

impl KeptBytes {
    pub fn get(&self) -> usize { self.0 }
    /// `more` bytes taken, unless the space's or the process's bound is
    /// passed.
    fn take(&mut self, more: usize) -> bool {
        if self.0.saturating_add(more) > MAX_KEPT_BYTES { return false; }
        let fits = |all: usize| all.checked_add(more).filter(|&n| n <= MAX_PROCESS_KEPT_BYTES);
        if process_kept(|c| c.try_update(Ordering::Relaxed, Ordering::Relaxed, fits)).is_err() { return false; }
        self.0 += more;
        true
    }
    /// Down to `bytes` (never more than it has).
    fn shrink_to(&mut self, bytes: usize) {
        let bytes = bytes.min(self.0);
        let less = self.0 - bytes;
        // Saturating: under test a space dropped on another thread than
        // its own gives back to that thread's count.
        let _ = process_kept(|c| c.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| Some(n.saturating_sub(less))));
        self.0 = bytes;
    }
}

impl Clone for KeptBytes {
    fn clone(&self) -> Self {
        process_kept(|c| c.fetch_add(self.0, Ordering::Relaxed));
        KeptBytes(self.0)
    }
}

impl Drop for KeptBytes {
    fn drop(&mut self) { self.shrink_to(0); }
}

/// Which of the segments a presentation space keeps: a name of its own, for
/// several may be called 0.
pub type Key = u64;

/// A segment.
#[derive(Clone, Default)]
pub struct Segment {
    /// Its name; 0 for one without.
    pub id: u32,
    /// `ATTR_*` as bits ([`attr_bit`]).
    pub attrs: u32,
    /// `GpiSetSegmentTransformMatrix`.
    pub transform: MatrixLf,
    /// Its viewing transform, for good since it was first opened.
    pub viewing: MatrixLf,
    /// Shared with a drawing that is under way.
    pub elements: Arc<Vec<Element>>,
    /// About how much they hold.
    bytes: usize,
}

impl Segment {
    pub fn has(&self, attr: u32) -> bool { has(self.attrs, attr) }
}

/// The bit of the segment attribute `attr` (`ATTR_*`, at most
/// `ATTR_PROP_VISIBLE`).
pub const fn attr_bit(attr: u32) -> u32 { 1 << attr }

/// Whether the attributes `attrs` have `attr`.
pub const fn has(attrs: u32, attr: u32) -> bool { attrs & attr_bit(attr) != 0 }

/// `attr` as a segment attribute.
pub fn checked_attr(attr: u32) -> Result<u32, u32> {
    match attr {
        ATTR_DETECTABLE | ATTR_VISIBLE | ATTR_CHAINED | ATTR_DYNAMIC | ATTR_FASTCHAIN | ATTR_PROP_DETECTABLE | ATTR_PROP_VISIBLE => Ok(attr),
        _ => Err(PMERR_INV_SEG_ATTR),
    }
}

/// A segment's attributes before `GpiSetInitialSegmentAttrs`.
const INITIAL_ATTRS: u32 = attr_bit(ATTR_VISIBLE) | attr_bit(ATTR_CHAINED) | attr_bit(ATTR_FASTCHAIN)
    | attr_bit(ATTR_PROP_DETECTABLE) | attr_bit(ATTR_PROP_VISIBLE);

/// What is being built from figures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bracket { Area, Path }

/// The open segment.
#[derive(Clone, Copy, Debug)]
struct Open {
    /// `None` for a nonretained one.
    key: Option<Key>,
    /// Whether what is put into it is drawn.
    draw: bool,
    /// Where the next element goes.
    at: usize,
    /// The area or path begun in it, when it only keeps: one that is drawn
    /// is the presentation space's.
    bracket: Option<Bracket>,
}

/// What `GpiOpenSegment` opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    /// Whether it is drawn as it comes.
    pub draw: bool,
    /// `None` for a nonretained one.
    pub key: Option<Key>,
    pub attrs: u32,
    pub viewing: MatrixLf,
}

/// A presentation space's segments.
#[derive(Clone)]
pub struct Segments {
    /// `DM_DRAW`, `DM_RETAIN` or `DM_DRAWANDRETAIN`.
    pub mode: u32,
    /// What a new segment's attributes are.
    pub initial_attrs: u32,
    all: BTreeMap<Key, Segment>,
    names: BTreeMap<u32, Key>,
    /// The chained segments, the first drawn first.
    chain: Vec<Key>,
    /// The dynamic segments that are drawn now: drawn again they go.
    drawn: BTreeSet<Key>,
    open: Option<Open>,
    next_key: Key,
    bytes: KeptBytes,
}

impl Default for Segments {
    fn default() -> Self {
        Segments {
            mode: DM_DRAW,
            initial_attrs: INITIAL_ATTRS,
            all: BTreeMap::new(),
            names: BTreeMap::new(),
            chain: Vec::new(),
            drawn: BTreeSet::new(),
            open: None,
            next_key: 0,
            bytes: KeptBytes::default(),
        }
    }
}

/// `id` as a segment's name: greater than 0.
pub fn segment_name(id: u32) -> Result<u32, u32> {
    if id as i32 > 0 { Ok(id) } else { Err(PMERR_INV_SEG_NAME) }
}

impl Segments {
    /// Whether what a call makes is kept, and whether it is drawn: the
    /// actual drawing mode (*GpiSetDrawingMode*'s table).
    pub fn modes(&self) -> (bool, bool) {
        self.open.map_or((false, true), |o| (o.key.is_some(), o.draw))
    }

    pub fn is_open(&self) -> bool { self.open.is_some() }

    /// The area or path begun in a segment that only keeps.
    pub fn kept_bracket(&self) -> Option<Bracket> { self.open?.bracket }

    /// `e` is only kept: whether it may stand where it would, and the area
    /// or path that is open after it.
    pub fn follow_bracket(&mut self, e: &Element) -> Result<(), u32> {
        let Some(open) = &mut self.open else { return Ok(()) };
        open.bracket = match (e, open.bracket) {
            (Element::BeginArea(_), None) => Some(Bracket::Area),
            (Element::BeginArea(_), Some(Bracket::Area)) => return Err(PMERR_ALREADY_IN_AREA),
            (Element::BeginArea(_), Some(Bracket::Path)) => return Err(PMERR_INV_IN_PATH),
            (Element::BeginPath, None) => Some(Bracket::Path),
            (Element::BeginPath, Some(Bracket::Path)) => return Err(PMERR_ALREADY_IN_PATH),
            (Element::BeginPath | Element::CloseFigure, Some(Bracket::Area)) => return Err(PMERR_INV_IN_AREA),
            (Element::EndArea, Some(Bracket::Area)) | (Element::EndPath, Some(Bracket::Path)) => None,
            (Element::EndArea, _) => return Err(PMERR_NOT_IN_AREA),
            (Element::EndPath, _) | (Element::CloseFigure, None) => return Err(PMERR_NOT_IN_PATH),
            (_, bracket) => bracket,
        };
        Ok(())
    }

    /// Whether what a call makes is drawn and not kept.
    pub fn draws_alone(&self) -> bool { self.modes() == (false, true) }

    /// The segment that is open and kept.
    pub fn open_key(&self) -> Option<Key> { self.open?.key }

    pub fn get(&self, key: Key) -> Option<&Segment> { self.all.get(&key) }

    pub fn chain(&self) -> &[Key] { &self.chain }

    /// What its elements hold.
    #[cfg(test)]
    pub fn bytes(&self) -> usize { self.bytes.get() }

    /// The segment called `id`.
    pub fn named(&self, id: u32) -> Result<Key, u32> {
        self.names.get(&segment_name(id)?).copied().ok_or(PMERR_SEG_NOT_FOUND)
    }

    /// Take the room for an element of `bytes` bytes in the open segment,
    /// which is answered: it counts as the segment's at once, and goes with
    /// it when another thread deletes it.
    pub fn reserve(&mut self, bytes: usize) -> Result<Key, u32> {
        let (key, segment) = self.open_key().and_then(|k| Some((k, self.all.get_mut(&k)?))).ok_or(PMERR_NOT_IN_SEG)?;
        if !self.bytes.take(bytes) { return Err(PMERR_SEG_STORE_LIMIT_EXCEEDED); }
        segment.bytes += bytes;
        Ok(key)
    }

    /// Give back room that was taken in `key`.
    pub fn release(&mut self, key: Key, bytes: usize) {
        let Some(segment) = self.all.get_mut(&key) else { return };
        segment.bytes = segment.bytes.saturating_sub(bytes);
        self.give_back(bytes);
    }

    fn give_back(&mut self, bytes: usize) { self.bytes.shrink_to(self.bytes.get().saturating_sub(bytes)); }

    /// Put `e`, whose room is taken in `key`, into it.
    pub fn keep(&mut self, key: Key, e: Element, bytes: usize) {
        match (self.open.as_mut().filter(|o| o.key == Some(key)), self.all.get_mut(&key)) {
            (Some(open), Some(segment)) => {
                Arc::make_mut(&mut segment.elements).insert(open.at, e);
                open.at += 1;
            }
            // Closed or deleted meanwhile.
            _ => self.release(key, bytes),
        }
    }

    /// The segments after all of these are deleted (`GpiResetPS`). Keys are
    /// not used again: a call of another thread may still have one.
    pub fn emptied(&self) -> Segments { Segments { next_key: self.next_key, ..Default::default() } }

    /// `GpiOpenSegment` of `id`, a new one's viewing transform being
    /// `viewing`.
    pub fn open(&mut self, id: u32, viewing: MatrixLf) -> Result<Opened, u32> {
        if (id as i32) < 0 { return Err(PMERR_INV_SEG_NAME); }
        if self.is_open() { return Err(PMERR_ALREADY_IN_SEG); }
        let attrs = self.initial_attrs;
        let chained = has(attrs, ATTR_CHAINED);
        // "The dynamic segment attribute is always ignored if the segment
        // is not currently chained."
        let dynamic = chained && has(attrs, ATTR_DYNAMIC);
        if id == 0 && dynamic { return Err(PMERR_DYNAMIC_SEG_ZERO_INV); }
        if id == 0 && !chained { return Err(PMERR_UNCHAINED_SEG_ZERO_INV); }
        // A nonretained segment: no kept one's name is looked at.
        if chained && self.mode == DM_DRAW {
            if dynamic { return Err(PMERR_INV_MODE_FOR_OPEN_DYN); }
            self.open = Some(Open { key: None, draw: true, at: 0, bracket: None });
            return Ok(Opened { draw: true, key: None, attrs, viewing });
        }
        if let Some(&key) = self.names.get(&id) {
            let s = &self.all[&key];
            if s.has(ATTR_CHAINED) && self.mode != DM_RETAIN { return Err(PMERR_INV_MODE_FOR_REOPEN_SEG); }
            // What is put into it goes before what it has ("the element
            // pointer set to 0").
            self.open = Some(Open { key: Some(key), draw: false, at: 0, bracket: None });
            return Ok(Opened { draw: false, key: Some(key), attrs: s.attrs, viewing: s.viewing });
        }
        let draw = chained && self.mode == DM_DRAWANDRETAIN;
        if dynamic && draw { return Err(PMERR_INV_MODE_FOR_OPEN_DYN); }
        if self.all.len() >= MAX_SEGMENTS { return Err(PMERR_SEG_STORE_LIMIT_EXCEEDED); }
        let key = self.next_key;
        self.next_key = self.next_key.wrapping_add(1);
        self.all.insert(key, Segment { id, attrs, viewing, ..Default::default() });
        if id != 0 { self.names.insert(id, key); }
        if chained { self.chain.push(key); }
        self.open = Some(Open { key: Some(key), draw, at: 0, bracket: None });
        Ok(Opened { draw, key: Some(key), attrs, viewing })
    }

    /// `GpiCloseSegment`; whether what was put into it was drawn.
    pub fn close(&mut self) -> Result<bool, u32> {
        self.open.take().map(|o| o.draw).ok_or(PMERR_NOT_IN_SEG)
    }

    /// The segments named `first` ..= `last`; `first` alone when `last` is
    /// before it. In the order of their names.
    fn in_range(&self, first: u32, last: u32) -> Result<Vec<(u32, Key)>, u32> {
        let (first, last) = (segment_name(first)?, segment_name(last)?);
        Ok(self.names.range(first..=last.max(first)).filter(|&(&id, _)| last >= first || id == first)
            .map(|(&id, &key)| (id, key)).collect())
    }

    /// Delete the segments named `first` ..= `last`; whether the open one
    /// was among them and is closed.
    pub fn delete(&mut self, first: u32, last: u32) -> Result<bool, u32> {
        let mut closed = false;
        let gone = self.in_range(first, last)?;
        for &(id, key) in &gone {
            self.names.remove(&id);
            let bytes = self.all.remove(&key).map_or(0, |s| s.bytes);
            self.give_back(bytes);
            self.drawn.remove(&key);
            if self.open_key() == Some(key) {
                self.open = None;
                closed = true;
            }
        }
        if !gone.is_empty() { self.chain.retain(|k| self.all.contains_key(k)); }
        Ok(closed)
    }

    /// Change attribute `attr` of `key`; one that becomes chained goes to
    /// the chain's end.
    pub fn set_attr(&mut self, key: Key, attr: u32, on: bool) {
        let Some(s) = self.all.get_mut(&key) else { return };
        let was = s.has(attr);
        s.attrs = if on { s.attrs | attr_bit(attr) } else { s.attrs & !attr_bit(attr) };
        if attr != ATTR_CHAINED || was == on { return; }
        if on { self.chain.push(key); } else { self.chain.retain(|&k| k != key); }
    }

    pub fn set_transform(&mut self, key: Key, transform: MatrixLf) {
        if let Some(s) = self.all.get_mut(&key) { s.transform = transform; }
    }

    /// Where the chained segment called `id` is in the chain.
    fn place(&self, id: u32) -> Result<usize, u32> {
        let key = self.named(id)?;
        self.chain.iter().position(|&k| k == key).ok_or(PMERR_SEG_NOT_CHAINED)
    }

    /// `GpiSetSegmentPriority`: `id` right before (`LOWER_PRI`) or after
    /// `reference`; for 0, at the chain's end (`LOWER_PRI`) or beginning,
    /// as the page has it.
    pub fn set_priority(&mut self, id: u32, reference: u32, order: i32) -> Result<(), u32> {
        let key = self.named(id)?;
        if id == reference { return Err(PMERR_SEG_AND_REFSEG_ARE_SAME); }
        // The page names no other error for one outside the chain.
        if reference != 0 { self.place(reference).map_err(|e| if e == PMERR_SEG_NOT_CHAINED { PMERR_SEG_NOT_FOUND } else { e })?; }
        self.chain.retain(|&k| k != key);
        let at = match (reference, order) {
            (0, LOWER_PRI) => self.chain.len(),
            (0, _) => 0,
            (_, LOWER_PRI) => self.place(reference)?,
            _ => self.place(reference)? + 1,
        };
        self.chain.insert(at, key);
        if let Some(s) = self.all.get_mut(&key) { s.attrs |= attr_bit(ATTR_CHAINED); }
        Ok(())
    }

    /// `GpiQuerySegmentPriority`: the named segment before (`LOWER_PRI`) or
    /// after `reference`; for 0, the first (`LOWER_PRI`) or last one. 0 for
    /// none.
    pub fn priority(&self, reference: u32, order: i32) -> Result<u32, u32> {
        let ids = |keys: &[Key]| keys.iter().filter_map(|k| self.all.get(k)).map(|s| s.id).filter(|&id| id != 0).collect::<Vec<_>>();
        let (from, order) = match reference {
            0 => (ids(&self.chain), -order),
            _ => {
                let at = self.place(reference)?;
                (ids(if order == LOWER_PRI { &self.chain[..at] } else { &self.chain[at + 1..] }), order)
            }
        };
        Ok(if order == LOWER_PRI { from.last() } else { from.first() }.copied().unwrap_or(0))
    }

    /// The chain from the segment called `first` to the one called `last`;
    /// to its end when that one does not come after it.
    pub fn section(&self, first: u32, last: u32) -> Result<&[Key], u32> {
        segment_name(last)?;
        let from = self.place(first)?;
        let to = self.place(last).ok().filter(|&to| to >= from).map_or(self.chain.len(), |to| to + 1);
        Ok(&self.chain[from..to])
    }

    pub fn is_dynamic(&self, key: Key) -> bool {
        self.all.get(&key).is_some_and(|s| s.has(ATTR_CHAINED) && s.has(ATTR_DYNAMIC))
    }

    /// Whether dynamic segment `key` is drawn now.
    pub fn is_drawn(&self, key: Key) -> bool { self.drawn.contains(&key) }

    /// Dynamic segment `key` was drawn, which shows or hides it.
    pub fn toggle_drawn(&mut self, key: Key) {
        if self.all.contains_key(&key) && !self.drawn.remove(&key) { self.drawn.insert(key); }
    }

    /// Everything was erased.
    pub fn forget_drawn(&mut self) { self.drawn.clear(); }

    /// The names of the segments in `first` ..= `last`.
    pub fn names(&self, first: u32, last: u32) -> Result<Vec<u32>, u32> {
        Ok(self.in_range(first, last)?.into_iter().map(|(id, _)| id).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn e(x: i32) -> Element { Element::Move((x, 0)) }

    fn put(s: &mut Segments, x: i32) {
        let bytes = e(x).bytes();
        let key = s.reserve(bytes).unwrap();
        s.keep(key, e(x), bytes);
    }

    fn held(s: &Segments, id: u32) -> Vec<i32> {
        let elements = &s.get(s.named(id).unwrap()).unwrap().elements;
        elements.iter().map(|e| if let Element::Move((x, _)) = e { *x } else { panic!("another element") }).collect()
    }

    fn open(s: &mut Segments, id: u32) -> Result<Opened, u32> { s.open(id, MatrixLf::IDENTITY) }

    /// *GpiSetDrawingMode*'s table of the actual drawing mode.
    #[test]
    fn the_actual_drawing_mode() {
        for (mode, chained, unchained) in [
            (DM_DRAW, (false, true), (true, false)),
            (DM_RETAIN, (true, false), (true, false)),
            (DM_DRAWANDRETAIN, (true, true), (true, false)),
        ] {
            let mut s = Segments { mode, ..Default::default() };
            assert_eq!(s.modes(), (false, true), "outside a segment");
            open(&mut s, 1).unwrap();
            assert_eq!(s.modes(), chained, "mode {mode}, chained");
            s.close().unwrap();
            s.initial_attrs &= !attr_bit(ATTR_CHAINED);
            open(&mut s, 2).unwrap();
            assert_eq!(s.modes(), unchained, "mode {mode}, unchained");
        }
    }

    #[test]
    fn opening_again_puts_before_what_is_there() {
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        open(&mut s, 1).unwrap();
        assert_eq!(open(&mut s, 2), Err(PMERR_ALREADY_IN_SEG));
        put(&mut s, 1);
        put(&mut s, 2);
        s.close().unwrap();
        open(&mut s, 1).unwrap();
        put(&mut s, 3);
        put(&mut s, 4);
        s.close().unwrap();
        assert_eq!(held(&s, 1), [3, 4, 1, 2]);
        assert_eq!(s.close(), Err(PMERR_NOT_IN_SEG));
        s.mode = DM_DRAWANDRETAIN;
        assert_eq!(open(&mut s, 1), Err(PMERR_INV_MODE_FOR_REOPEN_SEG));
        // Drawn only: the kept one is not looked at.
        s.mode = DM_DRAW;
        open(&mut s, 1).unwrap();
        s.close().unwrap();
        assert_eq!(held(&s, 1), [3, 4, 1, 2]);
    }

    #[test]
    fn what_cannot_be_opened() {
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        assert_eq!(open(&mut s, u32::MAX), Err(PMERR_INV_SEG_NAME));
        // Any number without a name.
        for _ in 0..2 {
            open(&mut s, 0).unwrap();
            s.close().unwrap();
        }
        assert_eq!((s.chain().len(), s.names(1, i32::MAX as u32).unwrap().len()), (2, 0));
        s.initial_attrs |= attr_bit(ATTR_DYNAMIC);
        assert_eq!(open(&mut s, 0), Err(PMERR_DYNAMIC_SEG_ZERO_INV));
        for mode in [DM_DRAW, DM_DRAWANDRETAIN] {
            s.mode = mode;
            assert_eq!(open(&mut s, 5), Err(PMERR_INV_MODE_FOR_OPEN_DYN));
        }
        s.initial_attrs &= !attr_bit(ATTR_CHAINED);
        assert_eq!(open(&mut s, 0), Err(PMERR_UNCHAINED_SEG_ZERO_INV));
        assert!(!s.is_open());
    }

    #[test]
    fn deleting_gives_the_room_back_and_closes() {
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        for id in 1..=4 {
            open(&mut s, id).unwrap();
            put(&mut s, id as i32);
            s.close().unwrap();
        }
        assert_eq!(s.names(2, 3).unwrap(), [2, 3]);
        assert_eq!(s.names(3, 2).unwrap(), [3], "the first alone");
        assert_eq!(s.names(0, 3), Err(PMERR_INV_SEG_NAME));
        assert_eq!(s.delete(3, 1), Ok(false));
        assert_eq!(s.names(1, 9).unwrap(), [1, 2, 4]);
        open(&mut s, 4).unwrap();
        assert_eq!(s.delete(1, 9), Ok(true), "the open one with them");
        assert!(!s.is_open() && s.chain().is_empty());
        assert_eq!(s.bytes.get(), 0);
        assert_eq!(s.delete(1, 9), Ok(false), "none is no error");
    }

    /// *GpiSetSegmentPriority* and *GpiQuerySegmentPriority*.
    #[test]
    fn the_chain_and_its_order() {
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        for id in [1, 2, 0, 3] {
            open(&mut s, id).unwrap();
            s.close().unwrap();
        }
        let order = |s: &Segments| s.chain().iter().map(|&k| s.get(k).unwrap().id).collect::<Vec<_>>();
        assert_eq!(s.priority(0, LOWER_PRI), Ok(1));
        assert_eq!(s.priority(0, HIGHER_PRI), Ok(3));
        assert_eq!(s.priority(3, LOWER_PRI), Ok(2), "past the one without a name");
        assert_eq!((s.priority(3, HIGHER_PRI), s.priority(1, LOWER_PRI)), (Ok(0), Ok(0)));
        assert_eq!(s.priority(9, LOWER_PRI), Err(PMERR_SEG_NOT_FOUND));
        s.set_priority(3, 1, LOWER_PRI).unwrap();
        assert_eq!(order(&s), [3, 1, 2, 0]);
        s.set_priority(3, 2, HIGHER_PRI).unwrap();
        assert_eq!(order(&s), [1, 2, 3, 0]);
        s.set_priority(1, 0, LOWER_PRI).unwrap();
        assert_eq!(order(&s), [2, 3, 0, 1]);
        s.set_priority(1, 0, HIGHER_PRI).unwrap();
        assert_eq!(order(&s), [1, 2, 3, 0]);
        assert_eq!(s.set_priority(1, 1, LOWER_PRI), Err(PMERR_SEG_AND_REFSEG_ARE_SAME));
        assert_eq!(s.set_priority(1, 9, LOWER_PRI), Err(PMERR_SEG_NOT_FOUND));
        // Out of the chain, and in again at its end.
        let two = s.named(2).unwrap();
        s.set_attr(two, ATTR_CHAINED, false);
        assert_eq!(order(&s), [1, 3, 0]);
        assert_eq!(s.priority(2, LOWER_PRI), Err(PMERR_SEG_NOT_CHAINED));
        s.set_attr(two, ATTR_CHAINED, true);
        assert_eq!(order(&s), [1, 3, 0, 2]);
        let section = |s: &Segments, a, b| s.section(a, b).map(<[Key]>::len);
        assert_eq!((section(&s, 3, 2), section(&s, 2, 1), section(&s, 1, 9)), (Ok(3), Ok(1), Ok(4)));
        assert_eq!(section(&s, 9, 1), Err(PMERR_SEG_NOT_FOUND));
    }

    #[test]
    fn segments_and_their_bytes_are_bounded() {
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        for _ in 0..MAX_SEGMENTS {
            open(&mut s, 0).unwrap();
            s.close().unwrap();
        }
        assert_eq!(open(&mut s, 1), Err(PMERR_SEG_STORE_LIMIT_EXCEEDED));
        s.delete(1, u32::MAX >> 1).unwrap();
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        open(&mut s, 1).unwrap();
        let key = s.reserve(MAX_KEPT_BYTES).unwrap();
        assert_eq!(s.reserve(1), Err(PMERR_SEG_STORE_LIMIT_EXCEEDED));
        s.release(key, 1);
        assert_eq!(s.reserve(1), Ok(key));
    }

    /// Another thread may delete the segment, or all, and open one while a
    /// call that has taken room draws: the element goes nowhere, and what
    /// is counted stays right.
    #[test]
    fn room_goes_with_its_segment() {
        let bytes = e(1).bytes();
        for reset in [false, true] {
            let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
            open(&mut s, 1).unwrap();
            let key = s.reserve(bytes).unwrap();
            if reset { s = Segments { mode: DM_RETAIN, ..s.emptied() }; } else { s.delete(1, 1).unwrap(); }
            assert_eq!(s.bytes(), 0);
            open(&mut s, 1).unwrap();
            put(&mut s, 5);
            s.keep(key, e(1), bytes);
            assert_eq!((held(&s, 1), s.bytes()), (vec![5], bytes), "kept late: {reset}");
            s.release(key, bytes);
            assert_eq!(s.bytes(), bytes, "given back late: {reset}");
        }
        // Closed only: the room was the segment's.
        let mut s = Segments { mode: DM_RETAIN, ..Default::default() };
        open(&mut s, 1).unwrap();
        let key = s.reserve(bytes).unwrap();
        s.close().unwrap();
        s.keep(key, e(1), bytes);
        assert_eq!((held(&s, 1), s.bytes()), (vec![], 0));
    }

    /// Code review 2026-12-17: the process's spaces share one bound, and
    /// each gives its part back when it goes. (Under test the count is the
    /// thread's, so the tests beside this one keep theirs.)
    #[test]
    fn the_process_bound_is_shared_and_given_back() {
        let mut all: Vec<KeptBytes> = Vec::new();
        let mut refused = false;
        for _ in 0..MAX_PROCESS_KEPT_BYTES / MAX_KEPT_BYTES + 1 {
            let mut k = KeptBytes::default();
            if !k.take(MAX_KEPT_BYTES) { refused = true; break; }
            assert!(!k.take(1), "one space's own bound");
            all.push(k);
        }
        assert!(refused, "the process's bound");
        assert!(process_kept(|c| c.load(Ordering::Relaxed)) <= MAX_PROCESS_KEPT_BYTES);
        drop(all);
        let mut k = KeptBytes::default();
        assert!(k.take(MAX_KEPT_BYTES / 2), "given back");
        k.shrink_to(10);
        assert_eq!(k.get(), 10);
    }
}
