//! Changes a line of text the way that the player asks for.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::Id;

/// A place in a text, seen from the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

/// What the player does to the text that is being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Puts text in place of what is selected.
    Insert(String),
    /// Moves the cursor. What it passes is selected if the second value is true.
    Move(Motion, bool),
    /// Removes what is selected or, without a selection, everything up to there.
    Delete(Motion),
    SelectAll,
    /// Asks for the selected text; see [`Interface::take_copied`](crate::Interface::take_copied).
    Copy,
    Cut,
    /// Shows text that an input method has not finished yet, and which part of it is
    /// marked, in bytes. It is not a part of the actual text. An empty one removes it.
    Compose(String, Option<(usize, usize)>),
    /// Ends editing because the text is complete.
    Submit,
    /// Ends editing because the player changed their mind.
    Cancel,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    Edit(Edit),
    /// The pointer went to a byte of the text, and selects if the second value is true.
    Point(usize, bool),
    /// The word at a byte of the text was selected.
    Word(usize),
}

/// A text field with a cursor in it.
#[derive(Clone, Debug)]
pub(crate) struct Editor {
    pub id: Id,
    /// The selection is between these two, in bytes.
    pub cursor: usize,
    pub anchor: usize,
    /// See [`Edit::Compose`].
    pub composed: String,
    pub marked: Option<(usize, usize)>,
    /// How many pixels are hidden on the left.
    pub scroll: f32,
    /// Since the previous frame.
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    pub changed: bool,
    pub submitted: bool,
    pub cancelled: bool,
    pub copied: Option<String>,
}

impl Editor {
    pub fn new(id: Id) -> Self {
        Self {
            id,
            cursor: 0,
            anchor: 0,
            composed: String::new(),
            marked: None,
            scroll: 0.0,
            events: Vec::new(),
        }
    }

    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// Does everything that happened since the last time. The text will not get longer than
    /// `max_length` characters.
    pub fn apply(&mut self, text: &mut String, max_length: usize) -> Outcome {
        let mut outcome = Outcome::default();
        for event in std::mem::take(&mut self.events) {
            // The game can change the text at any time.
            self.cursor = floor(text, self.cursor);
            self.anchor = floor(text, self.anchor);
            match event {
                Event::Point(index, select) => self.go(floor(text, index), select),
                Event::Word(index) => {
                    let word = word_at(text, floor(text, index));
                    (self.anchor, self.cursor) = (word.start, word.end);
                }
                Event::Edit(edit) => self.edit(edit, text, max_length, &mut outcome),
            }
        }
        self.cursor = floor(text, self.cursor);
        self.anchor = floor(text, self.anchor);
        outcome
    }

    fn edit(&mut self, edit: Edit, text: &mut String, max_length: usize, outcome: &mut Outcome) {
        let selection = self.selection();
        match edit {
            Edit::Insert(inserted) => {
                let kept = text.chars().count() - text[selection.clone()].chars().count();
                let space = max_length.saturating_sub(kept);
                // Line breaks and tabs have no place in a single line.
                let inserted: String = inserted
                    .chars()
                    .map(|c| if c.is_whitespace() { ' ' } else { c })
                    .filter(|c| !c.is_control())
                    .take(space)
                    .collect();
                if !inserted.is_empty() {
                    self.replace(selection, &inserted, text);
                    outcome.changed = true;
                }
            }
            Edit::Move(motion, select) => {
                let target = match motion {
                    // Leaves the selection at the end that the key points to.
                    Motion::Left if !select && !selection.is_empty() => selection.start,
                    Motion::Right if !select && !selection.is_empty() => selection.end,
                    _ => target(text, self.cursor, motion),
                };
                self.go(target, select);
            }
            Edit::Delete(motion) => {
                let range = match selection.is_empty() {
                    true => {
                        let target = target(text, self.cursor, motion);
                        self.cursor.min(target)..self.cursor.max(target)
                    }
                    false => selection,
                };
                if !range.is_empty() {
                    self.replace(range, "", text);
                    outcome.changed = true;
                }
            }
            Edit::SelectAll => (self.anchor, self.cursor) = (0, text.len()),
            Edit::Copy | Edit::Cut if selection.is_empty() => {}
            Edit::Copy => outcome.copied = Some(text[selection].to_owned()),
            Edit::Cut => {
                outcome.copied = Some(text[selection.clone()].to_owned());
                outcome.changed = true;
                self.replace(selection, "", text);
            }
            Edit::Compose(composed, marked) => {
                let valid = |i: usize| composed.is_char_boundary(i);
                self.marked = marked.filter(|&(start, end)| valid(start) && valid(end));
                self.composed = composed;
            }
            Edit::Submit => outcome.submitted = true,
            Edit::Cancel => outcome.cancelled = true,
        }
    }

    fn go(&mut self, target: usize, select: bool) {
        self.cursor = target;
        if !select {
            self.anchor = target;
        }
    }

    fn replace(&mut self, range: Range<usize>, with: &str, text: &mut String) {
        let end = range.start + with.len();
        text.replace_range(range, with);
        self.go(end, false);
    }
}

/// The closest valid place that is not after `index`.
fn floor(text: &str, index: usize) -> usize {
    text.floor_char_boundary(index)
}

fn target(text: &str, from: usize, motion: Motion) -> usize {
    let (before, after) = text.split_at(from);
    let is_space = |part: &str| part.chars().all(char::is_whitespace);
    match motion {
        // What looks like one letter can consist of several characters.
        Motion::Left => from - before.graphemes(true).next_back().map_or(0, str::len),
        Motion::Right => from + after.graphemes(true).next().map_or(0, str::len),
        Motion::WordLeft => {
            let mut words = before.split_word_bound_indices().rev();
            let word = words.find(|(_, word)| !is_space(word));
            word.map_or(0, |(start, _)| start)
        }
        Motion::WordRight => {
            let mut words = after.split_word_bound_indices().skip(1);
            let word = words.find(|(_, word)| !is_space(word));
            word.map_or(text.len(), |(start, _)| from + start)
        }
        Motion::Start => 0,
        Motion::End => text.len(),
    }
}

fn word_at(text: &str, index: usize) -> Range<usize> {
    let words = text.split_word_bound_indices();
    let mut words = words.map(|(start, word)| start..start + word.len());
    // After the last letter, it is still the last word.
    let word = words.find(|word| index < word.end || word.end == text.len());
    word.unwrap_or(0..0)
}

#[cfg(test)]
mod tests;
