//! Ready-made elements. They only use what games can use as well, so they also
//! serve as examples for making others.

use std::{hash::Hash, ops::RangeInclusive};

use glam::{Vec2, Vec4};

use crate::{
    Align, Anchor, Edges, Id, Justify, Length, Response, Style, TextStyle, Ui,
    ui::{Behavior, Line},
};

const ROW_HEIGHT: f32 = 24.0;

/// Options for a [text field](Ui::text_field_with).
#[derive(Clone, Copy, Debug)]
pub struct TextField<'a> {
    /// Shown while there is no text.
    pub placeholder: &'a str,
    /// In characters.
    pub max_length: usize,
    /// By default, it is as wide as the container.
    pub width: Length,
    /// Whether the player can write at once when the field appears.
    pub autofocus: bool,
}

impl Default for TextField<'_> {
    fn default() -> Self {
        Self {
            placeholder: "",
            max_length: 1000,
            width: Length::Fraction(1.0),
            autofocus: false,
        }
    }
}

/// What the player does with a [text field](Ui::text_field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldResponse {
    /// For [`Ui::edit`].
    pub id: Id,
    /// The player is writing.
    pub editing: bool,
    /// The text is different from the previous frame.
    pub changed: bool,
    /// The player finished with Enter.
    pub submitted: bool,
    /// The player left with Escape. The text stays the way it is.
    pub cancelled: bool,
}

impl Ui {
    /// Text in the style of the theme.
    pub fn label(&mut self, text: impl Into<String>) {
        self.text(text, self.theme.text);
    }

    /// Returns whether it was clicked. The label is also its key; see
    /// [`id`](Self::id).
    pub fn button(&mut self, label: &str) -> bool {
        self.button_with_key(label, label)
    }

    /// A button whose label can change while it is selected.
    pub fn button_with_key(&mut self, key: impl Hash, label: &str) -> bool {
        let id = self.id(key);
        let response = self.response(id);
        let style = Style {
            padding: Edges::symmetric(18.0, 8.0),
            justify: Justify::Center,
            corner_radius: 6.0,
            ..self.widget_style(&response, Style::row(0.0))
        };
        self.interactive(id, style, |ui| ui.label(label));
        response.clicked
    }

    /// A box to turn something on or off. Returns whether it was changed.
    pub fn checkbox(&mut self, label: &str, checked: &mut bool) -> bool {
        let id = self.id(label);
        let response = self.response(id);
        if response.clicked {
            *checked = !*checked;
        }
        let row = Style {
            height: ROW_HEIGHT.into(),
            ..Style::row(10.0)
        };
        let square = Style {
            width: 20.0.into(),
            height: 20.0.into(),
            corner_radius: 5.0,
            ..self.widget_style(&response, Style::default())
        };
        let mark = Style {
            width: 10.0.into(),
            height: 10.0.into(),
            anchor: Some(Anchor::CENTER),
            background: self.theme.accent,
            corner_radius: 3.0,
            ..Default::default()
        };
        self.interactive(id, row, |ui| {
            ui.container(square, |ui| {
                if *checked {
                    ui.container(mark, |_| {});
                }
            });
            ui.label(label);
        });
        response.clicked
    }

    /// A handle to drag along a line that is as wide as the container. Returns
    /// whether the value was changed.
    pub fn slider(&mut self, key: impl Hash, value: &mut f32, range: RangeInclusive<f32>) -> bool {
        let (start, end) = range.into_inner();
        let id = self.id(key);
        let response = self.response(id);

        let old = *value;
        if response.held
            && let Some(pointer) = response.pointer
        {
            *value = start + (end - start) * pointer.x.clamp(0.0, 1.0);
        }
        if response.steps != 0 {
            let changed = *value + (end - start) * 0.05 * response.steps as f32;
            *value = changed.clamp(start.min(end), start.max(end));
        }

        let fraction = match end - start {
            0.0 => 0.0,
            length => ((*value - start) / length).clamp(0.0, 1.0),
        };
        let area = Style {
            width: Length::Fraction(1.0),
            min_width: 80.0.into(),
            height: ROW_HEIGHT.into(),
            justify: Justify::Center,
            ..Default::default()
        };
        let handle = Style {
            width: 16.0.into(),
            height: 16.0.into(),
            anchor: Some(Vec2::new(fraction, 0.5)),
            background: self.theme.text.color,
            // Not a border, because that would hide most of the handle.
            corner_radius: 8.0,
            ..Default::default()
        };
        let ring = Style {
            width: 24.0.into(),
            height: 24.0.into(),
            anchor: Some(Anchor::CENTER),
            border_color: self.theme.focus,
            border_width: if response.focused { 2.0 } else { 0.0 },
            corner_radius: 12.0,
            ..Default::default()
        };
        self.adjustable(id, area, |ui| {
            ui.progress(fraction, ui.theme.accent);
            ui.container(handle, |ui| ui.container(ring, |_| {}));
        });
        *value != old
    }

    /// A line of text that the player can change.
    ///
    /// Clicking on it or selecting it with the keyboard places a cursor in it. It works in
    /// the usual way from there on: with the arrow keys, Shift to select, Ctrl to move by
    /// words, and the clipboard. Enter, Escape and clicking elsewhere end it. Until then, no
    /// keys reach the game.
    pub fn text_field(&mut self, key: impl Hash, text: &mut String) -> FieldResponse {
        self.text_field_with(key, text, TextField::default())
    }

    pub fn text_field_with(
        &mut self,
        key: impl Hash,
        text: &mut String,
        options: TextField,
    ) -> FieldResponse {
        const LINE_HEIGHT: f32 = 1.35;
        let id = self.id(key);
        if options.autofocus && !self.is_known(id) {
            self.edit(id);
        }
        let response = self.response(id);
        let (outcome, editor) = self.apply_edits(id, text, options.max_length);
        let editing = editor.is_some();

        let theme = self.theme;
        let mut line = Line {
            id,
            text: text.clone(),
            style: theme.text,
            placeholder: None,
            selection: 0..0,
            selection_color: theme.accent.with_w(0.45),
            composed: 0..0,
            cursor: None,
        };
        if let Some(editor) = editor {
            line.selection = editor.selection();
            line.cursor = Some(editor.cursor);
            if !editor.composed.is_empty() {
                // This will replace the selection when it is finished.
                let start = line.selection.start;
                line.text
                    .replace_range(line.selection.clone(), &editor.composed);
                line.composed = start..start + editor.composed.len();
                let (from, to) = editor
                    .marked
                    .unwrap_or((editor.composed.len(), editor.composed.len()));
                line.selection = start + from.min(to)..start + from.max(to);
                line.cursor = Some(start + to);
            }
        }
        if line.text.is_empty() {
            let color = theme.text.color;
            let style = TextStyle {
                color: color.with_w(color.w * 0.5),
                ..theme.text
            };
            line.placeholder = Some((options.placeholder.to_owned(), style));
        }

        let field = Style {
            width: options.width,
            min_width: 80.0.into(),
            padding: Edges::symmetric(12.0, 8.0),
            background: theme.held,
            border_color: match editing || response.focused {
                true => theme.focus,
                false => theme.idle,
            },
            border_width: match editing || response.focused || response.hovered {
                true => 2.0,
                false => 1.0,
            },
            corner_radius: 6.0,
            ..Default::default()
        };
        let inside = Style {
            width: Length::Fraction(1.0),
            height: (theme.text.size * LINE_HEIGHT).into(),
            ..Default::default()
        };
        self.behaving(id, Behavior::Editable, field, |ui| ui.line(inside, line));
        FieldResponse {
            id,
            editing,
            changed: outcome.changed,
            submitted: outcome.submitted,
            cancelled: outcome.cancelled,
        }
    }

    /// A line that is filled up to a part from 0 to 1, for example to show health.
    pub fn progress(&mut self, fraction: f32, color: Vec4) {
        const HEIGHT: f32 = 6.0;
        let line = Style {
            width: Length::Fraction(1.0),
            min_width: 80.0.into(),
            height: HEIGHT.into(),
            background: self.theme.idle,
            corner_radius: HEIGHT / 2.0,
            ..Default::default()
        };
        let filled = Style {
            width: Length::Fraction(fraction.clamp(0.0, 1.0)),
            height: HEIGHT.into(),
            background: color,
            corner_radius: HEIGHT / 2.0,
            ..Default::default()
        };
        self.container(line, |ui| ui.container(filled, |_| {}));
    }

    fn widget_style(&self, response: &Response, style: Style) -> Style {
        let theme = &self.theme;
        Style {
            background: if response.held {
                theme.held
            } else if response.hovered || response.focused {
                theme.hovered
            } else {
                theme.idle
            },
            border_color: theme.focus,
            border_width: if response.focused { 2.0 } else { 0.0 },
            align: Align::Center,
            ..style
        }
    }
}
