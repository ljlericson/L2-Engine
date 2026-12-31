use super::*;
use Motion::*;

/// `|` stands for the cursor, and `[` for the other end of the selection.
fn after(before: &str, edits: impl IntoIterator<Item = Edit>) -> (String, Outcome) {
    after_with_limit(before, 100, edits)
}

fn after_with_limit(
    before: &str,
    limit: usize,
    edits: impl IntoIterator<Item = Edit>,
) -> (String, Outcome) {
    let cursor = before.replace('[', "").find('|').unwrap();
    let anchor = before.replace('|', "").find('[').unwrap_or(cursor);
    let mut text = before.replace(['|', '['], "");
    let mut editor = Editor::new(Id::for_tests());
    (editor.cursor, editor.anchor) = (cursor, anchor);
    editor.events = edits.into_iter().map(Event::Edit).collect();
    let outcome = editor.apply(&mut text, limit);
    (shown(&editor, &text), outcome)
}

fn shown(editor: &Editor, text: &str) -> String {
    let mut shown = text.to_owned();
    let mut marks = vec![(editor.cursor, '|')];
    if editor.anchor != editor.cursor {
        marks.push((editor.anchor, '['));
    }
    marks.sort();
    for (index, mark) in marks.into_iter().rev() {
        shown.insert(index, mark);
    }
    shown
}

fn insert(text: &str) -> Edit {
    Edit::Insert(text.into())
}

#[test]
fn typing_replaces_what_is_selected() {
    let (text, outcome) = after("ab|d", [insert("c")]);
    assert_eq!(text, "abc|d");
    assert!(outcome.changed);
    assert_eq!(after("a[bc|d", [insert("xyz")]).0, "axyz|d");
    assert_eq!(after("a|bc[d", [insert("ü")]).0, "aü|d");
}

#[test]
fn the_cursor_moves_by_letters_words_and_to_the_ends() {
    let cases = [
        ("ab|c", Left, "a|bc"),
        ("|abc", Left, "|abc"),
        ("ab|c", Right, "abc|"),
        ("abc|", Right, "abc|"),
        // One letter made of two characters, and a flag made of two as well.
        ("ae\u{301}|b", Left, "a|e\u{301}b"),
        ("|🇸🇪b", Right, "🇸🇪|b"),
        ("one two  thr|ee", WordLeft, "one two  |three"),
        ("one two  |three", WordLeft, "one |two  three"),
        ("o|ne two  three", WordRight, "one |two  three"),
        ("one two|  three", WordRight, "one two  |three"),
        ("one two  th|ree", WordRight, "one two  three|"),
        ("ab|c", Start, "|abc"),
        ("a|bc", End, "abc|"),
    ];
    for (before, motion, expected) in cases {
        let (text, outcome) = after(before, [Edit::Move(motion, false)]);
        assert_eq!(text, expected, "{motion:?} in {before}");
        assert!(!outcome.changed);
    }
}

#[test]
fn moving_can_select_and_ends_a_selection() {
    let right = |select| Edit::Move(Right, select);
    assert_eq!(after("a|bcd", [right(true), right(true)]).0, "a[bc|d");
    // It stops at the end of the selection instead of moving on.
    assert_eq!(after("a[bc|d", [right(false)]).0, "abc|d");
    assert_eq!(after("a[bc|d", [Edit::Move(Left, false)]).0, "a|bcd");
    assert_eq!(after("a|bcd", [Edit::SelectAll]).0, "[abcd|");
}

#[test]
fn deleting_takes_the_selection_or_what_is_next_to_the_cursor() {
    let cases = [
        ("ab|c", Left, "a|c"),
        ("ab|c", Right, "ab|"),
        ("one two|", WordLeft, "one |"),
        ("|one two", WordRight, "|two"),
        ("a[bc|d", Left, "a|d"),
        ("a[bc|d", WordRight, "a|d"),
    ];
    for (before, motion, expected) in cases {
        let (text, outcome) = after(before, [Edit::Delete(motion)]);
        assert_eq!(text, expected, "{motion:?} in {before}");
        assert!(outcome.changed);
    }
    assert!(!after("|abc", [Edit::Delete(Left)]).1.changed);
}

#[test]
fn copying_and_cutting_need_a_selection() {
    let (text, outcome) = after("a[bc|d", [Edit::Copy]);
    assert_eq!((text.as_str(), outcome.changed), ("a[bc|d", false));
    assert_eq!(outcome.copied.as_deref(), Some("bc"));
    let (text, outcome) = after("a[bc|d", [Edit::Cut]);
    assert_eq!((text.as_str(), outcome.changed), ("a|d", true));
    assert_eq!(outcome.copied.as_deref(), Some("bc"));
    assert_eq!(
        after("ab|", [Edit::Cut]),
        ("ab|".into(), Outcome::default())
    );
}

#[test]
fn text_stays_on_one_line_and_within_its_length() {
    assert_eq!(after("|", [insert("a\nb\tc\u{7}")]).0, "a b c|");
    assert_eq!(after_with_limit("ab|", 4, [insert("cdef")]).0, "abcd|");
    assert_eq!(after_with_limit("[abcd|", 4, [insert("äöüßx")]).0, "äöüß|");
    let (text, outcome) = after_with_limit("abcd|", 4, [insert("e")]);
    assert_eq!((text.as_str(), outcome.changed), ("abcd|", false));
}

#[test]
fn the_game_can_change_the_text_in_the_meantime() {
    let mut editor = Editor::new(Id::for_tests());
    (editor.cursor, editor.anchor) = (5, 2);
    // The cursor would be in the middle of a letter or outside.
    let mut text = "aüü".to_owned();
    editor.events.push(Event::Edit(insert("b")));
    editor.apply(&mut text, 100);
    assert_eq!(shown(&editor, &text), "ab|");
    text.clear();
    editor.apply(&mut text, 100);
    assert_eq!(editor.selection(), 0..0);
}

#[test]
fn the_pointer_places_the_cursor_and_selects() {
    let mut editor = Editor::new(Id::for_tests());
    let mut text = "one two".to_owned();
    let mut point = |event| {
        editor.events.push(event);
        editor.apply(&mut text, 100);
        shown(&editor, &text)
    };
    assert_eq!(point(Event::Point(1, false)), "o|ne two");
    assert_eq!(point(Event::Point(5, true)), "o[ne t|wo");
    assert_eq!(point(Event::Word(5)), "one [two|");
    assert_eq!(point(Event::Word(7)), "one [two|");
    assert_eq!(point(Event::Word(0)), "[one| two");
}
