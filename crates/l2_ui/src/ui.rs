use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};

use glam::{Vec2, Vec4};
use l2_render::{Rect, TextureHandle};

use crate::{
    Anchor, Length, Style, TextStyle, Theme,
    edit::{Editor, Event, Outcome},
};

/// Recognizes an element from one frame to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Id(u64);

impl Id {
    fn new(parent: Option<Id>, key: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        parent.hash(&mut hasher);
        key.hash(&mut hasher);
        Self(hasher.finish())
    }

    #[cfg(test)]
    pub fn for_tests() -> Self {
        Self::new(None, "test")
    }
}

/// What the player does with an interactive element.
///
/// This is based on where the element was in the previous frame, since the new
/// layout is only known when everything has been described.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Response {
    /// The pointer is above it.
    pub hovered: bool,
    /// It was pressed and not released yet, even if the pointer has moved away.
    pub held: bool,
    /// It was pressed and released, or chosen with the keyboard.
    pub clicked: bool,
    /// It is selected with the keyboard.
    pub focused: bool,
    /// Where the pointer is, from 0 at the top left to 1 at the bottom right of the
    /// element. It can also be outside.
    pub pointer: Option<Vec2>,
    /// How often right was pressed minus how often left was pressed, for elements
    /// made with [`Ui::adjustable`].
    pub steps: i32,
}

/// What happened to the elements of the previous frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct Interaction {
    pub pointer: Option<Vec2>,
    pub rects: HashMap<Id, Rect>,
    pub hovered: Option<Id>,
    pub held: Option<Id>,
    pub focused: Option<Id>,
    /// Pressed since the previous frame, even if released again.
    pub pressed: Vec<Id>,
    pub clicked: Vec<Id>,
    pub steps: i32,
    /// The text field that the keyboard is for.
    pub editing: Option<Id>,
    /// That field, and others that were left since the previous frame.
    pub editors: Vec<Editor>,
    /// Text for the clipboard.
    pub copied: Option<String>,
}

impl Interaction {
    pub fn editor(&mut self) -> Option<&mut Editor> {
        let id = self.editing?;
        self.editors.iter_mut().find(|editor| editor.id == id)
    }

    /// Places a cursor in a text field.
    pub fn edit(&mut self, id: Id) {
        if self.editing != Some(id) {
            self.stop_editing();
            self.editing = Some(id);
            if self.editor().is_none() {
                self.editors.push(Editor::new(id));
            }
        }
    }

    pub fn stop_editing(&mut self) {
        if let Some(editor) = self.editor() {
            editor.composed.clear();
        }
        self.editing = None;
    }

    pub fn push(&mut self, event: Event) {
        if let Some(editor) = self.editor() {
            editor.events.push(event);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Behavior {
    #[default]
    Passive,
    Interactive,
    /// Interactive, and uses left and right itself.
    Adjustable,
    /// Interactive, and players can write into it.
    Editable,
}

pub(crate) enum Content {
    Empty,
    Text(String, TextStyle),
    Image(TextureHandle, Vec4),
    Line(Line),
}

/// The inside of a text field.
pub(crate) struct Line {
    /// The field.
    pub id: Id,
    /// Includes what is not finished yet.
    pub text: String,
    pub style: TextStyle,
    /// Shown instead of an empty text.
    pub placeholder: Option<(String, TextStyle)>,
    pub selection: Range<usize>,
    pub selection_color: Vec4,
    /// A part with a line below.
    pub composed: Range<usize>,
    /// `None` unless this is being edited.
    pub cursor: Option<usize>,
}

pub(crate) struct Element {
    pub style: Style,
    pub content: Content,
    /// Index of an earlier element.
    pub parent: Option<usize>,
    pub id: Option<Id>,
    pub behavior: Behavior,
    /// 0 for the ordinary interface, and one more for each modal on top.
    pub layer: usize,
}

/// Describes the interface for one frame.
///
/// Elements appear below each other, or as the [`Style`] of the container says
/// that they are in. The outermost container covers the whole screen.
pub struct Ui {
    /// The look of the widgets described after a change.
    pub theme: Theme,
    pub(crate) elements: Vec<Element>,
    pub(crate) layers: usize,
    parent: usize,
    scope: Option<Id>,
    used: HashSet<Id>,
    pub(crate) interaction: Interaction,
    size: Vec2,
}

impl Ui {
    pub(crate) fn new(size: Vec2, theme: Theme, interaction: Interaction) -> Self {
        let screen = Element {
            style: Style {
                width: Length::Fraction(1.0),
                height: Length::Fraction(1.0),
                ..Default::default()
            },
            content: Content::Empty,
            parent: None,
            id: None,
            behavior: Behavior::Passive,
            layer: 0,
        };
        Self {
            theme,
            elements: vec![screen],
            layers: 0,
            parent: 0,
            scope: None,
            used: HashSet::new(),
            interaction,
            size,
        }
    }

    /// Size of the screen in points.
    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// Adds an element and describes what is in it.
    pub fn container<R>(&mut self, style: Style, contents: impl FnOnce(&mut Self) -> R) -> R {
        let element = self.element(style, Content::Empty);
        self.inside(element, contents)
    }

    /// Adds an element that covers everything so far and keeps the pointer and the
    /// arrow, Tab, Enter and Space keys from the game. Use it for menus.
    ///
    /// The keyboard can only select elements in a modal.
    pub fn modal<R>(&mut self, style: Style, contents: impl FnOnce(&mut Self) -> R) -> R {
        let parent = std::mem::replace(&mut self.parent, 0);
        let style = Style {
            anchor: Some(Anchor::TOP_LEFT),
            width: Length::Fraction(1.0),
            height: Length::Fraction(1.0),
            ..style
        };
        let element = self.element(style, Content::Empty);
        self.layers += 1;
        self.elements[element].layer = self.layers;
        let result = self.inside(element, contents);
        self.parent = parent;
        result
    }

    pub fn text(&mut self, text: impl Into<String>, style: TextStyle) {
        self.element(Style::default(), Content::Text(text.into(), style));
    }

    /// Fills an element with a texture, multiplied by a color.
    pub fn image(&mut self, texture: TextureHandle, tint: Vec4, style: Style) {
        self.element(style, Content::Image(texture, tint));
    }

    /// Names an element for use with [`response`](Self::response) and
    /// [`interactive`](Self::interactive).
    ///
    /// The key should stay the same for as long as the element exists. If several
    /// elements in the same [`scope`](Self::scope) use one key, they are told apart
    /// by their order.
    pub fn id(&mut self, key: impl Hash) -> Id {
        let mut id = Id::new(self.scope, key);
        while !self.used.insert(id) {
            id = Id::new(Some(id), "next");
        }
        id
    }

    /// Separates keys inside from the same ones elsewhere. Use this for each entry
    /// of a list that can change.
    pub fn scope<R>(&mut self, key: impl Hash, contents: impl FnOnce(&mut Self) -> R) -> R {
        let id = self.id(key);
        let scope = self.scope.replace(id);
        let result = contents(self);
        self.scope = scope;
        result
    }

    pub fn response(&self, id: Id) -> Response {
        let interaction = &self.interaction;
        let is = |other: Option<Id>| other == Some(id);
        let focused = is(interaction.focused);
        Response {
            hovered: is(interaction.hovered),
            held: is(interaction.held) || interaction.pressed.contains(&id),
            clicked: interaction.clicked.contains(&id),
            focused,
            pointer: interaction
                .pointer
                .zip(interaction.rects.get(&id))
                .map(|(pointer, rect)| (pointer - rect.min) / rect.size().max(Vec2::ONE)),
            steps: if focused { interaction.steps } else { 0 },
        }
    }

    /// Adds an element that can be clicked, like a button.
    pub fn interactive<R>(
        &mut self,
        id: Id,
        style: Style,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.behaving(id, Behavior::Interactive, style, contents)
    }

    /// Adds an interactive element that is changed with the left and right keys
    /// while it is selected, like a slider.
    pub fn adjustable<R>(
        &mut self,
        id: Id,
        style: Style,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.behaving(id, Behavior::Adjustable, style, contents)
    }

    /// Whether the player is writing into this [text field](Self::text_field).
    pub fn is_editing(&self, id: Id) -> bool {
        self.interaction.editing == Some(id)
    }

    /// Lets the player write into a [text field](Self::text_field).
    pub fn edit(&mut self, id: Id) {
        self.interaction.edit(id);
    }

    /// Whether the element was there in the previous frame.
    pub(crate) fn is_known(&self, id: Id) -> bool {
        self.interaction.rects.contains_key(&id)
    }

    /// Does what the player did to a text.
    pub(crate) fn apply_edits(
        &mut self,
        id: Id,
        text: &mut String,
        max_length: usize,
    ) -> (Outcome, Option<Editor>) {
        let interaction = &mut self.interaction;
        let editor = interaction.editors.iter_mut().find(|e| e.id == id);
        let Some(editor) = editor else {
            return Default::default();
        };
        let mut outcome = editor.apply(text, max_length);
        if let Some(copied) = outcome.copied.take() {
            interaction.copied = Some(copied);
        }
        let editing = interaction.editing == Some(id);
        (outcome, editing.then(|| editor.clone()))
    }

    pub(crate) fn line(&mut self, style: Style, line: Line) {
        self.element(style, Content::Line(line));
    }

    pub(crate) fn behaving<R>(
        &mut self,
        id: Id,
        behavior: Behavior,
        style: Style,
        contents: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let element = self.element(style, Content::Empty);
        self.elements[element].id = Some(id);
        self.elements[element].behavior = behavior;
        self.inside(element, contents)
    }

    fn element(&mut self, style: Style, content: Content) -> usize {
        self.elements.push(Element {
            style,
            content,
            parent: Some(self.parent),
            id: None,
            behavior: Behavior::Passive,
            layer: self.elements[self.parent].layer,
        });
        self.elements.len() - 1
    }

    fn inside<R>(&mut self, element: usize, contents: impl FnOnce(&mut Self) -> R) -> R {
        let parent = std::mem::replace(&mut self.parent, element);
        let result = contents(self);
        self.parent = parent;
        result
    }
}
