// SPDX-License-Identifier: GPL-3.0-or-later
//! From a reading to phrases (ADR-0241), as Mozc's `converter/` does it
//! (immutable_converter.cc, nbest_generator.cc and segmenter.cc, © Google
//! Inc., BSD-3-Clause), without a system call: `src/input/sdk_tests.rs`
//! includes this file and runs it on the host.
//!
//! Every word that a part of the reading can stand for is a node of a
//! lattice. A word costs what its rareness costs, and two beside each other
//! what the dictionary says of their classes. The cheapest way through the
//! lattice is the text, the classes say where its phrases end, and the next
//! best ways between two such ends are what is offered for a phrase. Of the
//! rules of `candidate_filter.cc`, which drop what nobody would choose, those
//! for signs, for verbs and for the cost are here; ADR-0241 names the others.

use alloc::collections::{BTreeSet, BinaryHeap};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;
use core::ops::Range;

use super::dictionary::{flag, katakana, Dictionary};

/// The longest reading converted, in letters.
pub const MAX_LETTERS: usize = 300;
/// The cost of a letter that is no word, of a digit, and of a run of letters
/// of one script.
const LETTER_COST: i32 = 32767;
const DIGIT_COST: i32 = 3000;
const RUN_COST: i32 = LETTER_COST / 2;
/// The logarithm of a thousand, as costs count: what is rarer than the best
/// by more is no way into or out of a phrase; and what a phrase costs that
/// would not end there.
const FAR: i32 = 3453;
/// Ways looked at for one more offer.
const MAX_WAYS: usize = 500;

/// A word in its place.
#[derive(Debug, Clone)]
struct Node {
    at: Range<usize>,
    left: u16,
    right: u16,
    own: i32,
    /// Of the cheapest way to its end, and the node before it on that way.
    cost: i32,
    before: Option<usize>,
    text: String,
}

/// What a phrase can be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub text: String,
    pub cost: i32,
}

/// A phrase: the letters it takes, and its offers, the best first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    pub letters: Range<usize>,
    pub offers: Vec<Offer>,
}

struct Lattice<'a> {
    dictionary: &'a Dictionary,
    nodes: Vec<Node>,
    begin: Vec<Vec<usize>>,
    end: Vec<Vec<usize>>,
}

/// The node before the first letter.
const START: usize = 0;

impl<'a> Lattice<'a> {
    /// The words of `reading`. `cuts`: letters where a phrase begins and that
    /// no word goes across.
    fn new(dictionary: &'a Dictionary, reading: &[char], cuts: &[usize]) -> Lattice<'a> {
        let n = reading.len();
        let mut l = Lattice { dictionary, nodes: Vec::new(), begin: alloc::vec![Vec::new(); n + 1], end: alloc::vec![Vec::new(); n + 1] };
        l.push(Node { at: 0..0, left: 0, right: 0, own: 0, cost: 0, before: None, text: String::new() });
        for at in 0..n {
            if at > 0 && l.end[at].is_empty() { continue; }
            let to = cuts.iter().copied().filter(|&c| c > at).min().unwrap_or(n);
            let rest = &reading[at..to];
            let letters = dictionary.letters(rest);
            for (len, w) in dictionary.prefixes(&letters) {
                let part: String = rest[..len].iter().collect();
                l.word(at..at + len, w.left, w.right, i32::from(w.cost), dictionary.text(&w, &part));
            }
            // What is no word of the dictionary.
            let script = |c: char| (c.is_ascii_digit(), c.is_ascii_alphabetic(), matches!(c, 'ァ'..='ヺ'));
            let first = script(rest[0]);
            let (class, cost) = if first.0 { (dictionary.number, DIGIT_COST) } else { (dictionary.unknown, LETTER_COST) };
            l.word(at..at + 1, class, class, cost, rest[0].into());
            let run = rest.iter().take_while(|&&c| script(c) == first).count();
            if run > 1 && (first.1 || first.2) { l.word(at..at + run, class, class, RUN_COST, rest[..run].iter().collect()); }
        }
        for &i in &l.begin[0].clone() { l.nodes[i].own += dictionary.begins(l.nodes[i].left); }
        for &i in &l.end[n].clone() { if i != START { l.nodes[i].own += dictionary.ends(l.nodes[i].right); } }
        // Behind the last letter.
        l.push(Node { at: n..n, left: 0, right: 0, own: 0, cost: 0, before: None, text: String::new() });
        for at in 0..=n { l.reach(at); }
        l
    }

    fn word(&mut self, at: Range<usize>, left: u16, right: u16, own: i32, text: String) {
        self.push(Node { at, left, right, own, cost: 0, before: None, text });
    }

    fn push(&mut self, node: Node) {
        let i = self.nodes.len();
        if i != START { self.begin[node.at.start].push(i); }
        if i == START || node.at.start < node.at.end { self.end[node.at.end].push(i); }
        self.nodes.push(node);
    }

    fn between(&self, a: usize, b: usize) -> i32 { self.dictionary.between(self.nodes[a].right, self.nodes[b].left) }

    /// The cheapest ways to the words that begin at `at`.
    fn reach(&mut self, at: usize) {
        for i in core::mem::take(&mut self.begin[at]) {
            let best = self.end[at].iter().map(|&b| (self.nodes[b].cost + self.between(b, i), b)).min_by_key(|b| b.0);
            if let Some((cost, before)) = best {
                self.nodes[i].cost = cost + self.nodes[i].own;
                self.nodes[i].before = Some(before);
            }
            self.begin[at].push(i);
        }
    }

    /// The nodes of the cheapest way, the start and the end with them.
    fn best(&self) -> Vec<usize> {
        let mut way = alloc::vec![self.nodes.len() - 1];
        while let Some(before) = way.last().and_then(|&i| self.nodes[i].before) { way.push(before); }
        way.reverse();
        way
    }

    /// Whether `way` begins with a verb in a form that what stands behind it
    /// does not take: `書います`, `買いて`.
    fn no_verb(&self, way: &[usize]) -> bool {
        let first = &self.nodes[way[0]];
        let hiragana = |c| matches!(c, 'ぁ'..='ゖ' | 'ー');
        if first.text.chars().all(hiragana) { return false; }
        let is = |class, flag| self.dictionary.is(class, flag);
        let wrong = |verb: u16, behind: u16| is(verb, flag::BEFORE_TE) && is(behind, flag::VERB_SUFFIX) && !is(behind, flag::TE) || is(verb, flag::NOT_BEFORE_TE) && is(behind, flag::TE);
        way.get(1).is_some_and(|&second| wrong(first.right, self.nodes[second].left)) || first.left != first.right && wrong(first.left, first.right)
    }

    fn phrase_ends(&self, a: usize, b: usize) -> bool {
        a == START || b == self.nodes.len() - 1 || self.dictionary.phrase_ends(self.nodes[a].right, self.nodes[b].left)
    }

    /// The best ways from behind node `from` to before node `to`, which are
    /// one phrase: at most `most` texts. `given`: the user said where it
    /// ends, so it need not begin and end where phrases do.
    fn offers(&self, from: usize, to: usize, best: &[usize], given: bool, most: usize) -> Vec<Offer> {
        let (start, end) = (self.nodes[from].at.end, self.nodes[to].at.start);
        let mut offers = Offers::default();
        offers.add(self, best, self.nodes[to].cost - self.nodes[to].own - self.nodes[from].cost);
        // Backwards from the end, the way so far with the cheapest way to
        // where it is first.
        let mut steps: Vec<Step> = Vec::new();
        let mut waiting = BinaryHeap::new();
        for &i in &self.begin[end] {
            let near = self.nodes[i].left != self.nodes[to].left && (self.nodes[i].cost - self.nodes[to].cost).abs() <= FAR && self.nodes[i].before != self.nodes[to].before;
            if i == to || near {
                waiting.push(Reverse((self.nodes[i].cost, steps.len())));
                steps.push(Step { node: i, after: None, so_far: 0 });
            }
        }
        let mut ways = 0;
        while let Some(Reverse((_, at))) = waiting.pop() {
            if offers.list.len() >= most || ways > MAX_WAYS { break; }
            ways += 1;
            let (node, so_far) = (steps[at].node, steps[at].so_far);
            if self.nodes[node].at.end == start && self.nodes[node].at.start < end {
                // At the start: the nodes from behind this one on.
                let mut way = Vec::new();
                let mut next = steps[at].after;
                while let Some(s) = next.map(|s| &steps[s]).filter(|s| s.after.is_some()) {
                    way.push(s.node);
                    next = s.after;
                }
                let before = offers.list.len();
                if !offers.add(self, &way, so_far) { break; }
                if offers.list.len() > before { ways = 0; }
                continue;
            }
            let begins = self.nodes[node].at.start;
            let (right_edge, left_edge) = (begins == end, begins == start);
            let mut cheapest: Option<(i32, usize)> = None;
            for &b in &self.end[begins] {
                let left = &self.nodes[b];
                if left.at.start < start && start < left.at.end { continue; }
                if left_edge && (left.cost - self.nodes[from].cost > FAR || (left.right == self.nodes[from].right && b != from)) { continue; }
                let edge = right_edge || left_edge;
                let ends = self.phrase_ends(b, node);
                let mut step = self.between(b, node);
                match (edge, ends) {
                    (false, true) => continue,
                    (true, false) if !given => continue,
                    (true, false) => step += FAR,
                    _ => {}
                }
                step += if right_edge { self.nodes[node].cost - self.nodes[to].cost } else { self.nodes[node].own };
                if left_edge { step += left.cost - self.nodes[from].cost; }
                let so_far = so_far + step;
                let whole = left.cost + so_far;
                let s = steps.len();
                if left_edge {
                    if cheapest.is_none_or(|c| whole < c.0) { cheapest = Some((whole, s)); steps.push(Step { node: b, after: Some(at), so_far }); }
                } else {
                    waiting.push(Reverse((whole, s)));
                    steps.push(Step { node: b, after: Some(at), so_far });
                }
            }
            if let Some(c) = cheapest { waiting.push(Reverse(c)); }
        }
        offers.list
    }
}

/// A node on a way from the end, and the step behind it.
struct Step { node: usize, after: Option<usize>, so_far: i32 }

/// Past so many offers only good ones are added.
const ENOUGH: usize = 3;
/// How much worse than the first an offer may be: at all, and without its
/// words going together about as well.
const MUCH_WORSE: i32 = 3 * FAR;
const WORSE: i32 = 2 * FAR;

/// The offers for a phrase, as they are found.
#[derive(Default)]
struct Offers {
    seen: BTreeSet<String>,
    list: Vec<Offer>,
    /// The first one's cost, and what of it is not its words' own.
    first: Option<(i32, i32)>,
}

impl Offers {
    /// Offer the text of `way`, unless nobody would choose it; `false` when
    /// no better one can follow.
    fn add(&mut self, l: &Lattice, way: &[usize], cost: i32) -> bool {
        let sign = |i: usize| l.dictionary.is(l.nodes[i].left, flag::SYMBOL);
        if way.is_empty() || way.len() > 1 && way.iter().any(|&i| sign(i)) || l.no_verb(way) { return true; }
        let joints: i32 = way.windows(2).map(|w| l.between(w[0], w[1])).sum();
        let (best, best_joints) = *self.first.get_or_insert((cost, joints));
        if self.list.len() > ENOUGH {
            if cost - best > MUCH_WORSE { return false; }
            if cost - best > WORSE && joints - best_joints > FAR { return true; }
        }
        let text: String = way.iter().map(|&i| l.nodes[i].text.as_str()).collect();
        if self.seen.insert(text.clone()) { self.list.push(Offer { text, cost }); }
        true
    }
}

/// How many of a phrase's offers are tried with the next phrase's, and how
/// many phrases words that belong together may be spread over.
const TRIED: usize = 12;
const SPREAD: usize = 3;

/// Where the offers of phrases beside each other make words that belong
/// together (`音頭を踊る`, not `温度を`), they come first. Mozc's
/// `rewriter/collocation_rewriter.cc` does the like, by a list of far more.
fn put_together(dictionary: &Dictionary, phrases: &mut [Phrase]) {
    for from in 0..phrases.len() {
        for to in from + 1..=phrases.len().min(from + SPREAD) {
            let Some(chosen) = dictionary.together().find_map(|t| spelt(&phrases[from..to], t, true)) else { continue };
            for (p, i) in phrases[from..to].iter_mut().zip(chosen.into_iter().rev()) { p.offers[..=i].rotate_right(1); }
            break;
        }
    }
}

/// The offers of `phrases`, the last one's first, that are written `text`
/// one after another; the first may begin with more, and the last end so.
fn spelt(phrases: &[Phrase], text: &str, first: bool) -> Option<Vec<usize>> {
    let (p, rest) = phrases.split_first()?;
    for (i, o) in p.offers.iter().take(TRIED).enumerate() {
        if rest.is_empty() {
            if if first { o.text.contains(text) } else { o.text.starts_with(text) } { return Some(alloc::vec![i]); }
            continue;
        }
        // Where in it the text begins, if it goes on behind it.
        let begins = if first { 0..o.text.len() } else { 0..1 };
        let taken = begins.filter(|&b| o.text.is_char_boundary(b)).find_map(|b| text.strip_prefix(&o.text[b..]).filter(|t| !t.is_empty()));
        if let Some(mut found) = taken.and_then(|t| spelt(rest, t, false)) {
            found.push(i);
            return Some(found);
        }
    }
    None
}

/// What `reading` says, phrase by phrase, each with at most `most` offers.
/// `cuts`: where the user has a phrase begin, and nowhere else up to the last
/// of them.
pub fn convert(dictionary: &Dictionary, reading: &[char], cuts: &[usize], most: usize) -> Vec<Phrase> {
    if reading.is_empty() || reading.len() > MAX_LETTERS { return Vec::new(); }
    let lattice = Lattice::new(dictionary, reading, cuts);
    let way = lattice.best();
    let given = cuts.iter().copied().max().unwrap_or(0);
    let mut phrases = Vec::new();
    let mut from = 0;
    for i in 1..way.len().saturating_sub(1) {
        let end = lattice.nodes[way[i]].at.end;
        let ends = if end == reading.len() { true } else if end <= given { cuts.contains(&end) } else { lattice.phrase_ends(way[i], way[i + 1]) };
        if !ends { continue; }
        let letters = lattice.nodes[way[from]].at.end..end;
        let mut offers = lattice.offers(way[from], way[i + 1], &way[from + 1..=i], letters.start < given || end <= given, most);
        // As it is typed, and in Katakana.
        let typed: String = reading[letters.clone()].iter().collect();
        for text in [typed.clone(), katakana(&typed)] {
            if !offers.iter().any(|o| o.text == text) { offers.push(Offer { text, cost: i32::MAX }); }
        }
        for text in dictionary.more(&typed) {
            if offers.len() >= most { break; }
            if !offers.iter().any(|o| o.text == text) { offers.push(Offer { text: text.into(), cost: i32::MAX }); }
        }
        phrases.push(Phrase { letters, offers });
        from = i;
    }
    put_together(dictionary, &mut phrases);
    phrases
}
