//! Widgets for values, made from nothing but their text.

use egui::{Color32, DragValue, TextEdit, Ui};

use super::syntax::{self, Kind, Node, Step};
use crate::scene::{
    format::{parse_part, quoted},
    number_text,
};

/// A part of a value, and its new text.
pub type Edit = (Vec<Step>, String);

/// Names to choose from.
pub struct Names<'a> {
    pub materials: &'a [String],
}

/// Shows a value in which nothing is left out, and returns what was changed.
pub fn show_value(ui: &mut Ui, text: &str, names: &Names) -> Option<Edit> {
    let node = syntax::parse(text)?;
    let mut path = Vec::new();
    let mut edit = None;
    let shown = Shown { text, names };
    shown.contents(ui, &node, "", &mut path, &mut edit);
    edit
}

struct Shown<'a> {
    text: &'a str,
    names: &'a Names<'a>,
}

impl Shown<'_> {
    /// A name, with its value next to it or below.
    fn row(
        &self,
        ui: &mut Ui,
        name: &str,
        step: Step,
        node: &Node,
        path: &mut Vec<Step>,
        edit: &mut Option<Edit>,
    ) {
        path.push(step);
        let title = name.replace('_', " ");
        if self.is_short(node) {
            ui.horizontal(|ui| {
                ui.label(title);
                self.contents(ui, node, name, path, edit);
            });
        } else {
            let variant = node.name(self.text);
            ui.label(match variant {
                "" => title,
                _ => format!("{title}: {variant}"),
            });
            ui.indent(path.len(), |ui| self.contents(ui, node, name, path, edit));
        }
        path.pop();
    }

    /// Whether it fits on one line.
    fn is_short(&self, node: &Node) -> bool {
        match &node.kind {
            Kind::Number | Kind::Text | Kind::Word => true,
            Kind::Tuple(items) => {
                items.len() <= 4 && items.iter().all(|item| item.kind == Kind::Number)
            }
            _ => false,
        }
    }

    fn contents(
        &self,
        ui: &mut Ui,
        node: &Node,
        name: &str,
        path: &mut Vec<Step>,
        edit: &mut Option<Edit>,
    ) {
        let own = node.text(self.text);
        match &node.kind {
            Kind::Number => {
                if let Some(new) = number(ui, own, "") {
                    *edit = Some((path.clone(), new));
                }
            }
            Kind::Word if own == "true" || own == "false" => {
                let mut on = own == "true";
                if ui.checkbox(&mut on, "").changed() {
                    *edit = Some((path.clone(), on.to_string()));
                }
            }
            Kind::Text if name == "material" => {
                let known: String = parse_part(own, own).unwrap_or_default();
                let mut chosen = known.clone();
                egui::ComboBox::from_id_salt(&*path)
                    .selected_text(&known)
                    .show_ui(ui, |ui| {
                        for material in self.names.materials {
                            ui.selectable_value(&mut chosen, material.clone(), material);
                        }
                    });
                if chosen != known {
                    *edit = Some((path.clone(), quoted(&chosen)));
                }
            }
            Kind::Text => {
                let known: String = parse_part(own, own).unwrap_or_default();
                if let Some(new) = line(ui, &known) {
                    *edit = Some((path.clone(), quoted(&new)));
                }
            }
            Kind::Word => {
                if let Some(new) = line(ui, own) {
                    *edit = Some((path.clone(), new));
                }
            }
            Kind::Fields(fields) => {
                for field in fields {
                    let step = Step::Field(field.name.clone());
                    self.row(ui, &field.name, step, &field.value, path, edit);
                }
            }
            Kind::Tuple(items) if self.is_short(node) => {
                self.numbers(ui, node, items, name, path, edit);
            }
            Kind::Tuple(items) => {
                for (i, item) in items.iter().enumerate() {
                    self.row(ui, &format!("{}", i + 1), Step::Index(i), item, path, edit);
                }
            }
            Kind::List(items) => self.list(ui, node, items, path, edit),
            Kind::Map(entries) => {
                for (key, value) in entries {
                    let key = key.text(self.text);
                    self.row(ui, key, Step::Key(key.to_owned()), value, path, edit);
                }
            }
        }
    }

    /// Several of them in one line, such as a place or a color.
    fn numbers(
        &self,
        ui: &mut Ui,
        node: &Node,
        items: &[Node],
        name: &str,
        path: &mut Vec<Step>,
        edit: &mut Option<Edit>,
    ) {
        let is_color = is_color(name) && items.len() >= 3;
        let letters = if is_color { "RGBA" } else { "XYZW" };
        for (i, (item, letter)) in items.iter().zip(letters.chars()).enumerate() {
            let prefix = if items.len() > 1 {
                format!("{letter} ")
            } else {
                String::new()
            };
            if let Some(new) = number(ui, item.text(self.text), &prefix) {
                path.push(Step::Index(i));
                *edit = Some((path.clone(), new));
                path.pop();
            }
        }
        if !is_color {
            return;
        }
        let values: Vec<f32> = items
            .iter()
            .filter_map(|item| item.text(self.text).parse().ok())
            .collect();
        let [r, g, b, rest @ ..] = &values[..] else {
            return;
        };
        // Lights can be brighter than what a picker can show.
        let strength = r.max(*g).max(*b).max(1.0);
        let mut color = [r, g, b].map(|value| (value / strength).max(0.0));
        if ui.color_edit_button_rgb(&mut color).changed() {
            let new = color.map(|value| value * strength);
            let new = new.iter().chain(rest).map(|value| number_text(*value));
            let new = new.collect::<Vec<_>>().join(", ");
            *edit = Some((path.clone(), format!("{}({new})", node.name(self.text))));
        }
    }

    fn list(
        &self,
        ui: &mut Ui,
        node: &Node,
        items: &[Node],
        path: &mut Vec<Step>,
        edit: &mut Option<Edit>,
    ) {
        let list = node.text(self.text);
        // On its own, so that it can be changed as a whole.
        let alone = syntax::parse(list);
        for (i, item) in items.iter().enumerate() {
            let removed = ui.horizontal(|ui| {
                let removed = ui.small_button("✖").on_hover_text("Remove").clicked();
                ui.vertical(|ui| {
                    let name = format!("{}", i + 1);
                    self.row(ui, &name, Step::Index(i), item, path, edit);
                });
                removed
            });
            if removed.inner
                && let Some(alone) = &alone
            {
                *edit = Some((path.clone(), syntax::remove(list, alone, i)));
            }
        }
        // There is nothing to tell what an item looks like if there is none.
        if let (Some(last), Some(alone)) = (items.last(), &alone)
            && ui.small_button("+ Another one").clicked()
        {
            let copy = last.text(self.text);
            let new = syntax::insert(list, alone, usize::MAX, copy);
            *edit = Some((path.clone(), new));
        }
        if items.is_empty() {
            ui.label(super::quiet("empty"));
        }
    }
}

fn is_color(name: &str) -> bool {
    name.contains("color") || matches!(name, "emissive" | "tint" | "absorption")
}

/// Returns the new text while it is being changed.
fn number(ui: &mut Ui, text: &str, prefix: &str) -> Option<String> {
    let is_whole = !text.contains(['.', 'e', 'E', 'n', 'N']);
    if is_whole && let Ok(mut value) = text.parse::<i64>() {
        let drag = DragValue::new(&mut value).speed(0.1).prefix(prefix);
        return ui.add(drag).changed().then(|| value.to_string());
    }
    let mut value: f32 = text.parse().ok()?;
    if !value.is_finite() {
        // Nobody can drag it anywhere from there.
        return line(ui, text);
    }
    let speed = (value.abs() * 0.01).clamp(0.01, 10.0);
    let drag = DragValue::new(&mut value)
        .speed(speed)
        .max_decimals(4)
        .prefix(prefix);
    ui.add(drag).changed().then(|| number_text(value))
}

/// Returns what was written when that is done.
pub fn line(ui: &mut Ui, text: &str) -> Option<String> {
    let id = ui.next_auto_id().with("line");
    let mut written: String = ui
        .data(|data| data.get_temp(id))
        .unwrap_or_else(|| text.to_owned());
    let response = ui.add(TextEdit::singleline(&mut written).desired_width(150.0));
    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp(id, written));
        return None;
    }
    ui.data_mut(|data| data.remove_temp::<String>(id));
    (response.lost_focus() && written != text).then_some(written)
}

pub fn problem(ui: &mut Ui, text: &str) {
    ui.colored_label(Color32::from_rgb(255, 130, 110), text);
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};

    use super::*;

    /// Shows the value to someone who does something, and returns the last change.
    fn edit(text: &str, frames: Vec<Vec<Event>>) -> Option<Edit> {
        let context = egui::Context::default();
        let text = RefCell::new(text.to_owned());
        let last = RefCell::new(None);
        let materials = ["wood".to_owned(), "stone".to_owned()];
        // The first frames only find out how large everything is.
        for events in [vec![], vec![]].into_iter().chain(frames) {
            let input = RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
                ..Default::default()
            };
            let mut output = context.run_ui(input, |ui| {
                let names = Names {
                    materials: &materials,
                };
                let shown = text.borrow().clone();
                if let Some((path, new)) = show_value(ui, &shown, &names) {
                    *text.borrow_mut() = syntax::set_part(&shown, &shown, &path, &new).unwrap();
                    last.replace(Some((path, new)));
                }
            });
            output.textures_delta.clear();
        }
        last.into_inner()
    }

    fn press(at: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn values_change_only_when_someone_does_something() {
        let text = r#"(shape: Cube(size: 1.0), on: true, color: (20.0, 11.0, 5.0),
            material: "wood", places: [(1.0, 2.0, 3.0)], more: {"a": Some(3)}, kind: Metal, x: ())"#;
        assert_eq!(edit(text, vec![vec![], vec![]]), None);
        // Nothing breaks, whatever the text is.
        for text in [
            "",
            "(",
            "()",
            "inf",
            "-1.5e10",
            "[[], [[1]]]",
            "'x'",
            "(1, \"a\")",
        ] {
            assert_eq!(edit(text, vec![]), None, "{text}");
        }
    }

    #[test]
    fn boxes_can_be_checked() {
        // Right of the name, in the first line.
        for x in 20..60 {
            let at = Pos2::new(x as f32, 12.0);
            let click = vec![
                vec![Event::PointerMoved(at)],
                vec![press(at, true)],
                vec![press(at, false)],
            ];
            if let Some((path, new)) = edit("(on: true)", click) {
                assert_eq!(path, [Step::Field("on".into())]);
                assert_eq!(new, "false");
                return;
            }
        }
        panic!("there is no box");
    }

    #[test]
    fn numbers_can_be_dragged() {
        for x in 20..100 {
            let at = Pos2::new(x as f32, 12.0);
            let there = at + Vec2::new(60.0, 0.0);
            let drag = vec![
                vec![Event::PointerMoved(at)],
                vec![press(at, true)],
                vec![Event::PointerMoved(there)],
                vec![Event::PointerMoved(there + Vec2::X)],
                vec![press(there, false)],
            ];
            if let Some((path, new)) = edit("(size: 1.0)", drag) {
                assert_eq!(path, [Step::Field("size".into())]);
                assert!(new.parse::<f32>().unwrap() > 1.0, "{new}");
                return;
            }
        }
        panic!("there is no number");
    }
}
