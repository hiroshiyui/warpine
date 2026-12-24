// SPDX-License-Identifier: GPL-3.0-or-later
//! Typing Bopomofo with libchewing's editor (ADR-0229): keys go in as its
//! keyboard events, and its state comes out as the engine's answers.

use alloc::string::String;
use alloc::vec::Vec;

use chewing::dictionary::StringTable;
use chewing::editor::{CharacterForm, Editor, EditorBuilder, EditorKeyBehavior, SymbolSelector, UserPhraseAddDirection};
use chewing::input::keycode::{self, Keycode};
use chewing::input::keymap::{QWERTY_MAP, map_ascii};
use chewing::input::keysym::{self, Keysym};
use chewing::input::{KeyState, KeyboardEvent};
use chewing::lm::{LoadMode, StaticDict, StaticLm};
use chewing::user::{UserDict, UserHistory};
use warpine_os2::ime::{Answer, Engine, Key, Kind, MAX_CANDIDATE, MAX_CANDIDATES, MAX_COMMIT, MAX_COMPOSITION, MAX_SEGMENTS};
use warpine_os2::sys;

use crate::saved::Learned;

/// The keys that take the candidates of a page.
const SELECT: &str = "1234567890";
const PAGE: usize = SELECT.len();
/// The candidates Warpine is told of at once: whole pages.
const WINDOW: usize = MAX_CANDIDATES / PAGE * PAGE;
/// The most syllables composed: past it the first words are typed.
const MOST_COMPOSED: usize = 40;
const CTRL: u16 = sys::KC_CTRL as u16;
const ALT: u16 = sys::KC_ALT as u16;
/// The modes: Bopomofo, and with full-width characters.
const MODE: &str = "注";
const MODE_WIDE: &str = "全注";

/// The files beside the program: the words, the dictionary, the language
/// model and the menu of symbols.
pub struct Data {
    pub words: Vec<u8>,
    pub dict: Vec<u8>,
    pub model: Vec<u8>,
    pub symbols: Vec<u8>,
}

/// Where what was learned is kept: as bytes, whole.
pub trait Keeper {
    fn keep(&mut self, what: Learned);
}

pub struct Composer<K> {
    editor: Editor,
    keeper: K,
    /// [`Learned`] has changed since it was kept.
    learned: bool,
}

/// The keys that do something but type nothing.
fn named(vk: u16) -> Option<(Keycode, Keysym)> {
    Some(match u32::from(vk) {
        sys::VK_BACKSPACE => (keycode::KEY_BACKSPACE, keysym::SYM_BACKSPACE),
        sys::VK_NEWLINE | sys::VK_ENTER => (keycode::KEY_ENTER, keysym::SYM_RETURN),
        sys::VK_TAB => (keycode::KEY_TAB, keysym::SYM_TAB),
        sys::VK_ESC => (keycode::KEY_ESC, keysym::SYM_ESC),
        sys::VK_DELETE => (keycode::KEY_DELETE, keysym::SYM_DELETE),
        sys::VK_LEFT => (keycode::KEY_LEFT, keysym::SYM_LEFT),
        sys::VK_RIGHT => (keycode::KEY_RIGHT, keysym::SYM_RIGHT),
        sys::VK_UP => (keycode::KEY_UP, keysym::SYM_UP),
        sys::VK_DOWN => (keycode::KEY_DOWN, keysym::SYM_DOWN),
        sys::VK_HOME => (keycode::KEY_HOME, keysym::SYM_HOME),
        sys::VK_END => (keycode::KEY_END, keysym::SYM_END),
        sys::VK_PAGEUP => (keycode::KEY_PAGEUP, keysym::SYM_PAGEUP),
        sys::VK_PAGEDOWN => (keycode::KEY_PAGEDOWN, keysym::SYM_PAGEDOWN),
        _ => return None,
    })
}

/// The character `key` types. Space may come without one.
fn typed(key: Key) -> Option<char> {
    if u32::from(key.vk) == sys::VK_SPACE { Some(' ') } else { key.ch }
}

/// `key` as libchewing takes it. The characters stand for the keys of a US
/// keyboard, on which the Bopomofo keyboard (DaChen) is defined.
fn event(key: Key) -> Option<KeyboardEvent> {
    let mut event = match (named(key.vk), typed(key)) {
        (Some((code, ksym)), _) => KeyboardEvent { code, ksym, state: 0 },
        (None, Some(ch)) => map_ascii(&QWERTY_MAP, u8::try_from(ch).ok()?),
        (None, None) => return None,
    };
    if event.is_invalid() { return None; }
    if key.shift() { event.state |= KeyState::Shift as u32; }
    if key.flags & CTRL != 0 { event.state |= KeyState::Control as u32; }
    Some(event)
}

impl<K: Keeper> Composer<K> {
    /// The words `learned` go into the editor too; what cannot be read of
    /// them is as nothing learned.
    pub fn new(data: Data, learned: Learned, keeper: K) -> Result<Composer<K>, &'static str> {
        let mut words = StringTable::from_reader(&data.words[..]).map_err(|_| "WORDS.BIN")?;
        let history = UserHistory::from_reader(&learned.history[..], &mut words).unwrap_or_else(|_| UserHistory::new());
        let phrases = UserDict::from_reader(&learned.phrases[..], &mut words).unwrap_or_else(|_| UserDict::new());
        let mut editor = EditorBuilder::new()
            .static_dict(StaticDict::from_reader(&data.dict[..]).map_err(|_| "DICT.BIN")?)
            .static_lm(StaticLm::from_reader(&data.model[..], LoadMode::Lazy).map_err(|_| "LM.BIN")?)
            .symbol_selector(SymbolSelector::new(&data.symbols[..]).map_err(|_| "SYMBOLS.DAT")?)
            .string_table(words).history_dict(history).user_dict(phrases)
            .build();
        editor.set_editor_options(|o| {
            o.candidates_per_page = PAGE;
            o.auto_commit_threshold = MOST_COMPOSED;
            // The whole of what is composed goes with Esc; Space offers the
            // candidates; those, and a phrase made by Ctrl and a digit, are of
            // the characters before the cursor, where it is after typing.
            o.esc_clear_all_buffer = true;
            o.space_is_select_key = true;
            o.phrase_choice_rearward = true;
            o.user_phrase_add_dir = UserPhraseAddDirection::Backward;
        });
        Ok(Composer { editor, keeper, learned: false })
    }

    /// Nothing is composed or offered.
    fn idle(&self) -> bool {
        self.editor.is_empty() && !self.editor.entering_syllable() && !self.editor.is_selecting()
    }

    /// The composition, its cursor and its segments: the words as
    /// converted, with the syllable being typed at the cursor.
    fn composition(&self) -> (String, usize, Vec<(usize, Kind)>) {
        let cursor = self.editor.cursor();
        let syllable = self.editor.syllable_buffer_display();
        let syllable = if self.editor.entering_syllable() { syllable.as_str() } else { "" };
        // The words a candidate would take the place of end at the cursor's.
        let chosen = match self.editor.all_candidates() {
            Ok(all) => cursor + 1 - all.first().map_or(1, |c| c.chars().count()).clamp(1, cursor + 1)..cursor + 1,
            Err(_) => 0..0,
        };
        let (mut text, mut segments, mut at) = (String::new(), Vec::new(), None);
        let mut composed = 0;
        for word in self.editor.intervals() {
            let chars = word.text.chars().count();
            let holds = (word.src.start..word.src.end).contains(&cursor);
            let kind = if word.src.start < chosen.end && chosen.start < word.src.end { Kind::Selected } else { Kind::Converted };
            // The cursor may be within the word, and the syllable is then too.
            let before = (cursor - word.src.start.min(cursor)).min(chars);
            if holds && at.is_none() { at = Some(composed + before); }
            if holds && !syllable.is_empty() {
                push(&mut text, &mut segments, word.text.chars().take(before), kind);
                push(&mut text, &mut segments, syllable.chars(), Kind::Raw);
                push(&mut text, &mut segments, word.text.chars().skip(before), kind);
            } else {
                push(&mut text, &mut segments, word.text.chars(), kind);
            }
            composed += chars;
        }
        let at = at.unwrap_or_else(|| {
            push(&mut text, &mut segments, syllable.chars(), Kind::Raw);
            composed
        });
        (text, at + syllable.chars().count(), segments)
    }

    fn answer(&self, taken: bool, commit: String) -> Answer {
        let (composition, cursor, mut segments) = self.composition();
        debug_assert!(composition.chars().count() <= MAX_COMPOSITION);
        if segments.len() > MAX_SEGMENTS { segments = Vec::from([(composition.chars().count(), Kind::Converted)]); }
        let page = self.editor.current_page_no().unwrap_or(0) * PAGE;
        let from = page / WINDOW * WINDOW;
        let candidates: Vec<String> = self.editor.all_candidates().unwrap_or_default().into_iter().skip(from).take(WINDOW)
            .map(|c| c.chars().take(MAX_CANDIDATE).collect()).collect();
        Answer {
            taken,
            commit: commit.chars().take(MAX_COMMIT).collect(),
            composition, cursor, segments,
            selected: if candidates.is_empty() { 0 } else { (page - from).min(candidates.len() - 1) },
            candidates,
            mode: String::from(if self.editor.editor_options().character_form == CharacterForm::Fullwidth { MODE_WIDE } else { MODE }),
            keys: String::from(SELECT),
        }
    }

    /// What the last key typed, which is told once; and what was learned
    /// with it is kept.
    fn committed(&mut self) -> String {
        let commit = String::from(self.editor.display_commit());
        self.editor.ack();
        if !commit.is_empty() { self.learned = true; }
        commit
    }

    fn keep(&mut self) {
        if !core::mem::take(&mut self.learned) { return; }
        let mut learned = Learned::default();
        let words = self.editor.string_table();
        // Neither says what it could not write: a vector takes all.
        if self.editor.user_history().to_writer(words, &mut learned.history).is_ok()
            && self.editor.user_dict().to_writer(words, &mut learned.phrases).is_ok() {
            self.keeper.keep(learned);
        }
    }
}

/// `chars` behind `text`, a segment of their own if there are any.
fn push(text: &mut String, segments: &mut Vec<(usize, Kind)>, chars: impl Iterator<Item = char>, kind: Kind) {
    let before = text.chars().count();
    text.extend(chars);
    let n = text.chars().count() - before;
    if n > 0 { segments.push((n, kind)); }
}

impl<K: Keeper> Engine for Composer<K> {
    fn focus(&mut self, _text: bool) -> Answer {
        self.editor.clear();
        self.editor.ack();
        self.answer(false, String::new())
    }

    fn key(&mut self, key: Key) -> Answer {
        let idle = self.idle();
        // A shortcut is the program's, but for libchewing's own while
        // something is composed: Ctrl and a digit makes a phrase of the
        // words by the cursor.
        let digit = typed(key).is_some_and(|c| c.is_ascii_digit());
        let shortcut = key.shortcut() && (idle || key.flags & ALT != 0 || !digit);
        if key.released() || shortcut { return self.answer(false, String::new()); }
        let Some(event) = event(key) else {
            // A key that is none of Bopomofo's, such as F1 or é.
            return self.answer(false, String::new());
        };
        let said = self.editor.process_keyevent(event);
        let commit = self.committed();
        self.learned |= key.flags & CTRL != 0 && said == EditorKeyBehavior::Absorb;
        // A key that types what it would without an engine is the
        // program's: it may not be in a text field's text, as Space on a
        // button.
        if idle && self.idle() && typed(key).is_some_and(|ch| commit.chars().eq([ch])) {
            self.learned = false;
            return self.answer(false, String::new());
        }
        self.keep();
        // While something is composed every key is for it: Left with
        // nothing before the cursor does not move the program's.
        let taken = said != EditorKeyBehavior::Ignore || !idle;
        self.answer(taken, commit)
    }

    fn choose(&mut self, index: usize) -> Answer {
        let page = self.editor.current_page_no().unwrap_or(0) * PAGE;
        // The page's own, as `select` counts from it.
        if let Some(n) = (page / WINDOW * WINDOW + index).checked_sub(page) {
            // One that is not there changes nothing.
            let _ = self.editor.select(n);
        }
        let commit = self.committed();
        self.keep();
        self.answer(true, commit)
    }
}
