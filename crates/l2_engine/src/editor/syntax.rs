//! Finds out where everything is in a piece of RON, without knowing what it means.
//!
//! Changes are made to the text itself, so everything else in it stays exactly as it was
//! written, including comments.

use std::ops::Range;

/// A value, and where it is in the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub span: Range<usize>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Number,
    /// In quotes.
    Text,
    /// Such as `true`, `None` or `Metal`.
    Word,
    /// `(a: 1, b: 2)`
    Fields(Vec<Field>),
    /// `(1, 2)`, and also `()`.
    Tuple(Vec<Node>),
    /// `[1, 2]`
    List(Vec<Node>),
    /// `{"a": 1}`
    Map(Vec<(Node, Node)>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    /// From its name to the end of its value.
    pub span: Range<usize>,
    pub value: Node,
}

/// One step on the way to a part of a value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Field(String),
    Index(usize),
    /// The key as it is written.
    Key(String),
}

pub fn parse(text: &str) -> Option<Node> {
    let mut parser = Parser {
        text,
        at: 0,
        depth: 0,
    };
    parser.skip();
    // Extensions that the file asks for.
    while parser.rest().starts_with("#!") {
        parser.at += parser.rest().find(']')? + 1;
        parser.skip();
    }
    let node = parser.value()?;
    parser.skip();
    parser.rest().is_empty().then_some(node)
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    /// Goes past spaces and comments.
    fn skip(&mut self) {
        self.at = skip(self.text, self.at);
    }

    fn eat(&mut self, symbol: char) -> bool {
        let found = self.rest().starts_with(symbol);
        if found {
            self.at += symbol.len_utf8();
        }
        found
    }

    fn word(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        let rest = rest.strip_prefix("r#").unwrap_or(rest);
        let begin = self.text.len() - rest.len();
        let is_part = |c: char| c.is_alphanumeric() || c == '_';
        let length = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        if length == 0 || rest.starts_with(|c: char| c.is_numeric()) {
            return None;
        }
        self.at = begin + length;
        Some(&rest[..length])
    }

    fn value(&mut self) -> Option<Node> {
        /// Nothing sensible is nested deeper.
        const DEEPEST: usize = 100;
        self.depth += 1;
        if self.depth > DEEPEST {
            return None;
        }
        self.skip();
        let start = self.at;
        let kind = match self.rest().chars().next()? {
            '(' => self.body()?,
            '[' => {
                self.at += 1;
                Kind::List(self.sequence(']', Self::value)?)
            }
            '{' => {
                self.at += 1;
                let entry = |parser: &mut Self| {
                    let key = parser.value()?;
                    parser.skip();
                    parser.eat(':').then_some(())?;
                    Some((key, parser.value()?))
                };
                Kind::Map(self.sequence('}', entry)?)
            }
            '"' | '\'' => {
                self.quoted()?;
                Kind::Text
            }
            '0'..='9' | '+' | '-' | '.' => {
                self.number();
                Kind::Number
            }
            _ if self.raw()? => Kind::Text,
            _ => {
                self.word()?;
                let end = self.at;
                self.skip();
                if self.rest().starts_with('(') {
                    self.body()?
                } else {
                    self.at = end;
                    Kind::Word
                }
            }
        };
        self.depth -= 1;
        Some(Node {
            span: start..self.at,
            kind,
        })
    }

    /// What is in parentheses.
    fn body(&mut self) -> Option<Kind> {
        self.at += 1;
        let start = self.at;
        self.skip();
        let has_names = self.word().is_some() && {
            self.skip();
            self.rest().starts_with(':')
        };
        self.at = start;
        if !has_names {
            return Some(Kind::Tuple(self.sequence(')', Self::value)?));
        }
        let field = |parser: &mut Self| {
            let start = parser.at;
            let name = parser.word()?.to_owned();
            parser.skip();
            parser.eat(':').then_some(())?;
            let value = parser.value()?;
            Some(Field {
                name,
                span: start..parser.at,
                value,
            })
        };
        Some(Kind::Fields(self.sequence(')', field)?))
    }

    fn sequence<T>(
        &mut self,
        end: char,
        mut item: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        let mut items = Vec::new();
        loop {
            self.skip();
            if self.eat(end) {
                return Some(items);
            }
            items.push(item(self)?);
            self.skip();
            if !self.eat(',') {
                return self.eat(end).then_some(items);
            }
        }
    }

    fn quoted(&mut self) -> Option<()> {
        let mut letters = self.rest().char_indices();
        let (_, quote) = letters.next()?;
        while let Some((i, letter)) = letters.next() {
            if letter == '\\' {
                letters.next();
            } else if letter == quote {
                self.at += i + 1;
                return Some(());
            }
        }
        None
    }

    /// Text like `r#"this"#`. Returns whether there was any.
    fn raw(&mut self) -> Option<bool> {
        let Some(rest) = self.rest().strip_prefix('r') else {
            return Some(false);
        };
        let inner = rest.trim_start_matches('#');
        if !inner.starts_with('"') {
            return Some(false);
        }
        let marks = &rest[..rest.len() - inner.len()];
        let end = format!("\"{marks}");
        let length = inner[1..].find(&end)?;
        self.at = self.text.len() - inner.len() + 1 + length + end.len();
        Some(true)
    }

    fn number(&mut self) {
        let mut before = 'e';
        let end = self.rest().find(|c: char| {
            let sign = matches!(c, '+' | '-') && matches!(before, 'e' | 'E');
            before = c;
            !(sign || c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
        });
        self.at += end.unwrap_or(self.rest().len());
    }
}

/// Where the next thing is that is neither a space nor a comment.
fn skip(text: &str, mut at: usize) -> usize {
    loop {
        let rest = &text[at..];
        let trimmed = rest.trim_start();
        at += rest.len() - trimmed.len();
        if trimmed.starts_with("//") {
            at += trimmed.find('\n').unwrap_or(trimmed.len());
        } else if trimmed.starts_with("/*") {
            at += block_comment(trimmed);
        } else {
            return at;
        }
    }
}

/// How long it is. There can be others inside.
fn block_comment(text: &str) -> usize {
    let mut depth = 0;
    let mut at = 0;
    while at < text.len() {
        let rest = &text.as_bytes()[at..];
        if rest.starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if rest.starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    text.len()
}

impl Node {
    pub fn text<'a>(&self, text: &'a str) -> &'a str {
        &text[self.span.clone()]
    }

    /// The name in front of the parentheses, as in `Cube(size: 1)`.
    pub fn name<'a>(&self, text: &'a str) -> &'a str {
        match self.kind {
            Kind::Fields(_) | Kind::Tuple(_) => {
                let own = self.text(text);
                own[..own.find('(').unwrap_or(0)].trim()
            }
            _ => "",
        }
    }

    pub fn field(&self, name: &str) -> Option<&Self> {
        let Kind::Fields(fields) = &self.kind else {
            return None;
        };
        let field = fields.iter().find(|field| field.name == name)?;
        Some(&field.value)
    }

    pub fn items(&self) -> &[Self] {
        match &self.kind {
            Kind::Tuple(items) | Kind::List(items) => items,
            _ => &[],
        }
    }

    fn step(&self, text: &str, step: &Step) -> Option<&Self> {
        match step {
            Step::Field(name) => self.field(name),
            Step::Index(index) => self.items().get(*index),
            Step::Key(name) => {
                let Kind::Map(entries) = &self.kind else {
                    return None;
                };
                let (_, value) = entries.iter().find(|(key, _)| key.text(text) == name)?;
                Some(value)
            }
        }
    }

    /// Where the things are that commas separate.
    fn parts(&self) -> Vec<Range<usize>> {
        match &self.kind {
            Kind::Fields(fields) => fields.iter().map(|field| field.span.clone()).collect(),
            Kind::Tuple(items) | Kind::List(items) => {
                items.iter().map(|item| item.span.clone()).collect()
            }
            Kind::Map(entries) => {
                let spans = entries.iter();
                spans.map(|(k, v)| k.span.start..v.span.end).collect()
            }
            Kind::Number | Kind::Text | Kind::Word => Vec::new(),
        }
    }

    /// Where the bracket is with which it begins.
    fn open(&self, text: &str) -> usize {
        match self.kind {
            Kind::Fields(_) | Kind::Tuple(_) => {
                self.span.start + self.text(text).find('(').unwrap_or(0)
            }
            _ => self.span.start,
        }
    }
}

pub fn replace(text: &str, span: Range<usize>, new: &str) -> String {
    [&text[..span.start], new, &text[span.end..]].concat()
}

/// The spaces at the start of a line.
fn indentation(text: &str, at: usize) -> &str {
    let line = &text[line_start(text, at)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// Whether nothing but a comment follows on the same line.
fn ends_line(text: &str, at: usize) -> bool {
    let rest = text[at..line_end(text, at)].trim();
    rest.is_empty() || rest.starts_with("//")
}

/// Adds something to a value with several parts, at this position among them. It gets a line
/// of its own if the others have that too.
pub fn insert(text: &str, node: &Node, index: usize, new: &str) -> String {
    let parts = node.parts();
    let open = node.open(text);
    let close = node.span.end - 1;
    let Some(first) = parts.first() else {
        let inner = &text[open + 1..close];
        let indent = indentation(text, open);
        let is_list = matches!(node.kind, Kind::List(_) | Kind::Map(_));
        return if let Some(newline) = inner.rfind('\n') {
            // There may be comments.
            let at = open + 1 + newline;
            let new = format!("\n{indent}    {new},");
            replace(text, at..at, &new)
        } else if is_list {
            let new = format!("\n{indent}    {new},\n{indent}");
            replace(text, close..close, &new)
        } else {
            replace(text, close..close, new)
        };
    };
    let has_lines = text[open..first.start].contains('\n');
    let index = index.min(parts.len());
    if index == 0 {
        let between = match has_lines {
            true => format!("\n{}", indentation(text, first.start)),
            false => " ".to_owned(),
        };
        let new = format!("{new},{between}");
        return replace(text, first.start..first.start, &new);
    }
    let before = &parts[index - 1];
    if !has_lines {
        return replace(text, before.end..before.end, &format!(", {new}"));
    }
    let indent = indentation(text, before.start);
    let comma = skip(text, before.end);
    let has_comma = text[comma..].starts_with(',');
    let after = if has_comma { comma + 1 } else { before.end };
    let at = match ends_line(text, after) {
        true => line_end(text, after),
        false => after,
    };
    let inserted = replace(text, at..at, &format!("\n{indent}{new},"));
    match has_comma {
        true => inserted,
        false => replace(&inserted, before.end..before.end, ","),
    }
}

/// Removes one of the parts of a value, and the whole line if nothing else is there.
pub fn remove(text: &str, node: &Node, index: usize) -> String {
    let parts = node.parts();
    let Some(part) = parts.get(index) else {
        return text.to_owned();
    };
    let comma = skip(text, part.end);
    let has_comma = text[comma..].starts_with(',');
    let end = if has_comma { comma + 1 } else { part.end };
    let line = line_start(text, part.start);
    if text[line..part.start].trim().is_empty() && ends_line(text, end) {
        let next = (line_end(text, end) + 1).min(text.len());
        return replace(text, line..next, "");
    }
    if has_comma {
        let rest = &text[end..];
        let spaces = rest.len() - rest.trim_start_matches(' ').len();
        replace(text, part.start..end + spaces, "")
    } else if index > 0 {
        replace(text, parts[index - 1].end..part.end, "")
    } else {
        replace(text, part.clone(), "")
    }
}

/// Changes a part of a value. `complete` is the same value with everything that `text` may
/// leave out, and that is where the path leads.
pub fn set_part(text: &str, complete: &str, path: &[Step], new: &str) -> Option<String> {
    let (node, full) = (parse(text)?, parse(complete)?);
    set_in(text, &node, complete, &full, path, new)
}

fn set_in(
    text: &str,
    node: &Node,
    complete: &str,
    full: &Node,
    path: &[Step],
    new: &str,
) -> Option<String> {
    let Some((step, rest)) = path.split_first() else {
        return Some(replace(text, node.span.clone(), new));
    };
    let next = full.step(complete, step)?;
    if node.name(text) == full.name(complete)
        && let Some(known) = node.step(text, step)
    {
        return set_in(text, known, complete, next, rest, new);
    }
    let changed = |node: &Node, path: &[Step]| {
        let part = node.text(complete);
        let node = parse(part)?;
        set_in(part, &node, part, &node, path, new)
    };
    let has_fields = match &node.kind {
        Kind::Fields(_) => true,
        Kind::Tuple(items) => items.is_empty(),
        _ => false,
    };
    if let Step::Field(name) = step
        && has_fields
        && node.name(text) == full.name(complete)
    {
        let field = format!("{name}: {}", changed(next, rest)?);
        return Some(insert(text, node, usize::MAX, &field));
    }
    // It was written in another way, such as one number for all directions.
    Some(replace(text, node.span.clone(), &changed(full, path)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str) -> Step {
        Step::Field(name.into())
    }

    #[test]
    fn everything_is_found() {
        let text = r##"
            // A comment (with: brackets, "quotes" and [more].
            Some(a: -1.5e-3, /* one /* nested */ comment */ b: (1, .5, +2), c: [], d: {
                "x\"y": Cube(size: 1_000), r#"raw " text"#: Metal,
            }, r#type: 'x', e: (), f: true)
        "##;
        let node = parse(text).unwrap();
        assert_eq!(node.name(text), "Some");
        let kind = |name: &str| &node.field(name).unwrap().kind;
        assert_eq!(*kind("a"), Kind::Number);
        assert_eq!(node.field("a").unwrap().text(text), "-1.5e-3");
        let numbers = node.field("b").unwrap().items();
        let numbers: Vec<_> = numbers.iter().map(|n| n.text(text)).collect();
        assert_eq!(numbers, ["1", ".5", "+2"]);
        assert_eq!(*kind("c"), Kind::List(vec![]));
        assert_eq!(*kind("e"), Kind::Tuple(vec![]));
        assert_eq!((kind("f"), kind("type")), (&Kind::Word, &Kind::Text));
        let Kind::Map(entries) = kind("d") else {
            panic!("no map");
        };
        assert_eq!(entries[0].0.text(text), r#""x\"y""#);
        assert_eq!(entries[0].1.name(text), "Cube");
        assert_eq!(entries[1].0.text(text), r##"r#"raw " text"#"##);

        for wrong in [
            "",
            "(",
            "(a: )",
            "[1 2]",
            "\"a",
            "(1) 2",
            "{1}",
            "(a: 1,, b: 2)",
        ] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
        assert_eq!(parse(&"(".repeat(100_000)), None);
    }

    #[test]
    fn things_are_added_the_way_the_others_are_written() {
        let add = |text: &str, index: usize, new: &str| {
            let changed = insert(text, &parse(text).unwrap(), index, new);
            assert!(parse(&changed).is_some(), "{changed}");
            changed
        };
        assert_eq!(add("()", 0, "a: 1"), "(a: 1)");
        assert_eq!(add("(a: 1)", 1, "b: 2"), "(a: 1, b: 2)");
        assert_eq!(add("(a: 1,)", 9, "b: 2"), "(a: 1, b: 2,)");
        assert_eq!(add("(a: 1)", 0, "b: 2"), "(b: 2, a: 1)");
        assert_eq!(add("[]", 0, "1"), "[\n    1,\n]");
        assert_eq!(
            add("[\n    // Nothing\n]", 0, "1"),
            "[\n    // Nothing\n    1,\n]"
        );
        let lines = "[\n    1, // one\n    2 // two\n]";
        assert_eq!(
            add(lines, 1, "x"),
            "[\n    1, // one\n    x,\n    2 // two\n]"
        );
        assert_eq!(
            add(lines, 2, "x"),
            "[\n    1, // one\n    2, // two\n    x,\n]"
        );
        assert_eq!(
            add(lines, 0, "x"),
            "[\n    x,\n    1, // one\n    2 // two\n]"
        );
    }

    #[test]
    fn things_are_removed_without_a_trace() {
        let cut = |text: &str, index: usize| {
            let changed = remove(text, &parse(text).unwrap(), index);
            assert!(parse(&changed).is_some(), "{changed}");
            changed
        };
        assert_eq!(cut("(a: 1, b: 2)", 0), "(b: 2)");
        assert_eq!(cut("(a: 1, b: 2)", 1), "(a: 1)");
        assert_eq!(cut("(a: 1)", 0), "()");
        let lines = "[\n    // Numbers\n    1, // one\n    2 // two\n]";
        assert_eq!(cut(lines, 0), "[\n    // Numbers\n    2 // two\n]");
        assert_eq!(cut(lines, 1), "[\n    // Numbers\n    1, // one\n]");
    }

    #[test]
    fn only_the_changed_part_is_replaced() {
        let complete = "(at: (0.0, 1.0, 0.0), size: 1.0, look: (color: (1.0, 1.0), on: true))";
        let set = |text: &str, path: &[Step], new: &str| {
            let changed = set_part(text, complete, path, new).unwrap();
            assert!(parse(&changed).is_some(), "{changed}");
            changed
        };
        let text = "(at: (0, /* up */ 1, 0))";
        let up = [field("at"), Step::Index(1)];
        assert_eq!(set(text, &up, "2"), "(at: (0, /* up */ 2, 0))");
        assert_eq!(
            set(text, &[field("size")], "3"),
            "(at: (0, /* up */ 1, 0), size: 3)"
        );
        assert_eq!(set("()", &[field("size")], "3"), "(size: 3)");
        let on = [field("look"), field("on")];
        assert_eq!(
            set("(size: 2)", &on, "false"),
            "(size: 2, look: (color: (1.0, 1.0), on: false))"
        );
        // One number instead of several.
        assert_eq!(set("(at: 5)", &up, "2"), "(at: (0.0, 2, 0.0))");
        // Another variant.
        let shape = set_part("Cube(size: 1)", "Ball(size: 1.0)", &[field("size")], "2");
        assert_eq!(shape.unwrap(), "Ball(size: 2)");
        assert_eq!(set_part(text, complete, &[field("other")], "1"), None);
    }
}
