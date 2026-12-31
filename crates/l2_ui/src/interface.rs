use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use glam::{Vec2, Vec4};
use l2_render::{Canvas, Rect, Renderer, TextureHandle};
use taffy::{AvailableSpace, NodeId, TaffyTree, prelude as layout};

use crate::{
    Align, Axis, Edges, Edit, Font, Id, Justify, Length, Style, Theme, Ui,
    edit::Event,
    text::{Text, TextKey},
    ui::{Behavior, Content, Element, Interaction, Line},
};

/// Ways to use a menu without a pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Up,
    Down,
    Left,
    Right,
    Next,
    Previous,
    /// Click the selected element.
    Confirm,
}

/// An element of the latest frame, for finding out what the pointer is above.
struct Target {
    rect: Rect,
    /// `None` if it only keeps clicks from what is behind it.
    id: Option<Id>,
    behavior: Behavior,
}

/// Where the text of a text field is.
struct ShownLine {
    key: TextKey,
    /// What can be seen of it.
    rect: Rect,
    scroll: f32,
}

/// The latest press of the pointer, to recognize double clicks.
struct Press {
    time: Instant,
    position: Vec2,
    count: u32,
}

/// Everything about the user interface that lasts longer than a frame.
///
/// Each frame, pass on the input, call [`start`](Self::start), describe the
/// interface, and pass it to [`finish`](Self::finish). Positions and sizes are in
/// pixels here.
pub struct Interface {
    /// The look that each frame starts with.
    pub theme: Theme,
    text: Text,
    tree: TaffyTree<usize>,
    /// Those that react to the pointer, from back to front.
    targets: Vec<Target>,
    lines: HashMap<Id, ShownLine>,
    last_press: Option<Press>,
    /// When the cursor in a text field was used, after which it stays visible for a while.
    last_edit: Instant,
    cursor: Option<Rect>,
    modal: bool,
    interaction: Interaction,
    canvas: Canvas,
    size: Vec2,
    scale: f32,
}

impl Default for Interface {
    fn default() -> Self {
        Self::new()
    }
}

impl Interface {
    pub fn new() -> Self {
        Self {
            theme: Theme::default(),
            text: Text::new(),
            tree: TaffyTree::new(),
            targets: Vec::new(),
            lines: HashMap::new(),
            last_press: None,
            last_edit: Instant::now(),
            cursor: None,
            modal: false,
            interaction: Interaction::default(),
            canvas: Canvas::default(),
            size: Vec2::ONE,
            scale: 1.0,
        }
    }

    /// Adds a font from the contents of a TrueType or OpenType file. Weights of the
    /// same family belong to the same font. Returns `None` for other data.
    pub fn add_font(&mut self, data: Vec<u8>) -> Option<Font> {
        self.text.add_font(data)
    }

    pub fn pointer_moved(&mut self, position: Vec2) {
        // Moving the pointer means that the keyboard is no longer in use.
        if self.interaction.pointer != Some(position) {
            self.interaction.focused = None;
        }
        self.interaction.pointer = Some(position);
        self.update_hovered();
        // Selects text while dragging.
        let editing = self.interaction.editing;
        if editing.is_some()
            && self.interaction.held == editing
            && self.last_press.as_ref().is_some_and(|p| p.count == 1)
        {
            self.point(true);
        }
    }

    /// The pointer left the window, or is used for something else.
    pub fn pointer_left(&mut self) {
        self.interaction.pointer = None;
        self.update_hovered();
    }

    /// Whether the pointer belongs to the interface instead of the game.
    pub fn wants_pointer(&self) -> bool {
        self.interaction.held.is_some()
            || self.interaction.pointer.is_some() && (self.modal || self.target().is_some())
    }

    /// The main button went down.
    pub fn pointer_pressed(&mut self) {
        let target = self.target();
        let editable = target.is_some_and(|target| target.behavior == Behavior::Editable);
        self.interaction.held = target.and_then(|target| target.id);
        self.interaction.pressed.extend(self.interaction.held);
        self.update_hovered();
        self.count_presses();
        match self.interaction.held.filter(|_| editable) {
            Some(id) => {
                self.interaction.edit(id);
                self.point(false);
            }
            None => self.stop_editing(),
        }
    }

    fn count_presses(&mut self) {
        const PAUSE: Duration = Duration::from_millis(400);
        const DISTANCE: f32 = 6.0;
        let Some(position) = self.interaction.pointer else {
            return;
        };
        let time = Instant::now();
        let last = self.last_press.as_ref().filter(|last| {
            time - last.time < PAUSE && last.position.distance(position) < DISTANCE * self.scale
        });
        let count = last.map_or(1, |last| last.count + 1);
        self.last_press = Some(Press {
            time,
            position,
            count,
        });
    }

    /// Moves the cursor in a text field to the pointer.
    fn point(&mut self, select: bool) {
        /// How far outside of the field the pointer has an effect, which scrolls the text.
        const MARGIN: f32 = 12.0;
        let interaction = &mut self.interaction;
        let line = interaction.editing.and_then(|id| self.lines.get(&id));
        let (Some(line), Some(pointer)) = (line, interaction.pointer) else {
            return;
        };
        // What an input method shows is not a part of the text yet.
        if interaction.editor().is_none_or(|e| !e.composed.is_empty()) {
            return;
        }
        let margin = MARGIN * self.scale;
        let (left, right) = (line.rect.min.x - margin, line.rect.max.x + margin);
        let x = pointer.x.max(left).min(right) - line.rect.min.x;
        let index = self.text.index_at(&line.key, x + line.scroll);
        interaction.push(match self.last_press.as_ref().map_or(1, |p| p.count) {
            2 if !select => Event::Word(index),
            3.. if !select => Event::Edit(Edit::SelectAll),
            _ => Event::Point(index, select),
        });
        self.last_edit = Instant::now();
    }

    /// Whether the player is writing into a text field, so that all keys are meant for it.
    pub fn is_editing(&self) -> bool {
        self.interaction.editing.is_some()
    }

    /// Changes the text that the player is writing. Does nothing without one.
    pub fn edit(&mut self, edit: Edit) {
        let ends = matches!(edit, Edit::Submit | Edit::Cancel);
        self.interaction.push(Event::Edit(edit));
        self.last_edit = Instant::now();
        if ends {
            // Lets the arrow keys go on from here.
            if self.modal {
                self.interaction.focused = self.interaction.editing;
            }
            self.stop_editing();
        }
    }

    pub fn stop_editing(&mut self) {
        self.interaction.stop_editing();
    }

    /// Text that belongs into the clipboard now.
    pub fn take_copied(&mut self) -> Option<String> {
        self.interaction.copied.take()
    }

    /// Where the cursor of the text field is, so that input methods can show their windows
    /// next to it. `None` if there is no cursor.
    pub fn text_cursor(&self) -> Option<Rect> {
        self.cursor
    }

    /// Whether the pointer is above a text field.
    pub fn points_at_text(&self) -> bool {
        let hovered = self.interaction.hovered;
        hovered.is_some_and(|id| self.lines.contains_key(&id))
    }

    pub fn pointer_released(&mut self) {
        let below = self.target().and_then(|target| target.id);
        if let Some(held) = self.interaction.held.take()
            && below == Some(held)
        {
            self.interaction.clicked.push(held);
        }
        self.update_hovered();
    }

    /// Returns whether the interface used the key, which is only so if a modal is
    /// open.
    pub fn navigate(&mut self, navigation: Navigation) -> bool {
        if !self.modal {
            return false;
        }
        let selectable: Vec<_> = self.targets.iter().filter(|t| t.id.is_some()).collect();
        let editing = self.interaction.editing;
        let focused = self.interaction.focused.or(editing);
        let current = selectable.iter().position(|target| target.id == focused);
        let current = current.filter(|_| focused.is_some());
        let count = selectable.len();
        let next = match (navigation, current) {
            (Navigation::Confirm, _) => {
                self.interaction.clicked.extend(focused);
                current
            }
            (Navigation::Left, Some(i)) if selectable[i].behavior == Behavior::Adjustable => {
                self.interaction.steps -= 1;
                current
            }
            (Navigation::Right, Some(i)) if selectable[i].behavior == Behavior::Adjustable => {
                self.interaction.steps += 1;
                current
            }
            _ if count == 0 => None,
            (Navigation::Previous | Navigation::Up, None) => Some(count - 1),
            (_, None) => Some(0),
            (Navigation::Next, Some(i)) => Some((i + 1) % count),
            (Navigation::Previous, Some(i)) => Some((i + count - 1) % count),
            (Navigation::Up, _) => neighbor(&selectable, current, Vec2::NEG_Y),
            (Navigation::Down, _) => neighbor(&selectable, current, Vec2::Y),
            (Navigation::Left, _) => neighbor(&selectable, current, Vec2::NEG_X),
            (Navigation::Right, _) => neighbor(&selectable, current, Vec2::X),
        };
        let chosen = next.map(|i| selectable[i]);
        self.interaction.focused = chosen.and_then(|target| target.id);
        let field = chosen.filter(|target| target.behavior == Behavior::Editable);
        match field.and_then(|target| target.id) {
            Some(id) if editing != Some(id) => {
                self.interaction.edit(id);
                self.edit(Edit::SelectAll);
            }
            Some(_) => {}
            None => self.stop_editing(),
        }
        true
    }

    /// Selects the first element of a modal if there is one and nothing is selected yet. Call
    /// this in every frame while the player uses a gamepad.
    pub fn select_any(&mut self) {
        let mut ids = self.targets.iter().filter_map(|target| target.id);
        let focused = self.interaction.focused;
        if self.modal && !ids.clone().any(|id| Some(id) == focused) {
            self.interaction.focused = ids.next();
        }
    }

    /// Begins a new frame for a screen of `size` pixels. A `scale` of 2 makes
    /// everything twice as large.
    pub fn start(&mut self, size: Vec2, scale: f32) -> Ui {
        self.size = size;
        self.scale = scale;
        let interaction = self.interaction.clone();
        self.interaction.pressed.clear();
        self.interaction.clicked.clear();
        self.interaction.steps = 0;
        Ui::new(size / scale, self.theme, interaction)
    }

    /// Arranges the elements and prepares drawing them.
    pub fn finish(&mut self, ui: Ui, renderer: &mut Renderer) {
        // It has changed what the player is writing.
        self.interaction.editing = ui.interaction.editing;
        self.interaction.editors = ui.interaction.editors;
        self.interaction.copied = ui.interaction.copied;
        self.lines.clear();
        self.cursor = None;

        self.text.start_frame(renderer);
        let rects = self.arrange(&ui.elements);

        self.canvas.clear();
        self.targets.clear();
        self.modal = ui.layers > 0;
        self.interaction.rects.clear();
        // Modals can be described before what they cover.
        let mut order: Vec<_> = (0..ui.elements.len()).collect();
        order.sort_by_key(|&i| ui.elements[i].layer);
        for i in order {
            let (element, rect) = (&ui.elements[i], rects[i]);
            self.draw(element, rect, renderer);
            // Everything behind a modal is out of reach.
            if element.layer < ui.layers {
                continue;
            }
            let interactive = element.behavior != Behavior::Passive;
            if interactive || element.style.blocks_clicks {
                self.targets.push(Target {
                    rect,
                    id: element.id,
                    behavior: element.behavior,
                });
            }
            if let Some(id) = element.id {
                self.interaction.rects.insert(id, rect);
            }
        }

        // Forget elements that disappeared.
        let interaction = &mut self.interaction;
        for id in [
            &mut interaction.held,
            &mut interaction.focused,
            &mut interaction.editing,
        ] {
            id.take_if(|id| !interaction.rects.contains_key(id));
        }
        let editing = interaction.editing;
        interaction.editors.retain(|e| Some(e.id) == editing);
        self.update_hovered();
    }

    /// Draws the latest frame on top of a canvas.
    pub fn paint(&self, canvas: &mut Canvas) {
        canvas.append(&self.canvas);
    }

    /// The foremost element at the pointer.
    fn target(&self) -> Option<&Target> {
        let pointer = self.interaction.pointer?;
        let mut targets = self.targets.iter().rev();
        targets.find(|target| target.rect.contains(pointer))
    }

    fn update_hovered(&mut self) {
        let below = self.target().and_then(|target| target.id);
        // While something is dragged, nothing else reacts.
        let held = self.interaction.held;
        self.interaction.hovered = below.filter(|_| held.is_none() || held == below);
    }

    /// Returns the place of each element.
    fn arrange(&mut self, elements: &[Element]) -> Vec<Rect> {
        const VALID: &str = "nodes are used right after creating them";
        let Self {
            text, tree, scale, ..
        } = self;
        tree.clear();
        let mut keys = Vec::with_capacity(elements.len());
        let mut nodes: Vec<NodeId> = Vec::with_capacity(elements.len());
        for (i, element) in elements.iter().enumerate() {
            let style = layout_style(&element.style, *scale);
            let node = tree.new_leaf_with_context(style, i).expect(VALID);
            if let Some(parent) = element.parent {
                tree.add_child(nodes[parent], node).expect(VALID);
            }
            nodes.push(node);
            keys.push(match &element.content {
                Content::Text(text, style) => Some(TextKey::new(text.clone(), style, *scale)),
                _ => None,
            });
        }

        let screen = layout::Size {
            width: AvailableSpace::Definite(self.size.x),
            height: AvailableSpace::Definite(self.size.y),
        };
        let mut measure = |known: layout::Size<Option<f32>>, space: layout::Size<_>, i: usize| {
            let Some(key) = &keys[i] else {
                return layout::Size::ZERO;
            };
            let width = known.width.or(match space.width {
                AvailableSpace::Definite(width) => Some(width),
                // As narrow as the longest word.
                AvailableSpace::MinContent => Some(0.0),
                AvailableSpace::MaxContent => None,
            });
            let size = text.measure(key, width);
            layout::Size {
                width: known.width.unwrap_or(size.x),
                height: known.height.unwrap_or(size.y),
            }
        };
        tree.compute_layout_with_measure(nodes[0], screen, |input, _, element, style| {
            let element = element.map_or(0, |i| *i);
            taffy::compute_leaf_layout(
                input,
                style,
                |_, _| 0.0,
                |known, space| measure(known, space, element),
            )
        })
        .expect(VALID);

        let mut rects: Vec<Rect> = Vec::with_capacity(elements.len());
        for (element, node) in elements.iter().zip(nodes) {
            let place = tree.layout(node).expect(VALID);
            let size = Vec2::new(place.size.width, place.size.height);
            let parent = match element.parent {
                Some(parent) => rects[parent],
                None => Rect::new(Vec2::ZERO, self.size),
            };
            let offset = match element.style.anchor {
                Some(anchor) => {
                    let Edges {
                        left,
                        top,
                        right,
                        bottom,
                    } = element.style.margin;
                    let start = Vec2::new(left, top) * *scale;
                    let end = Vec2::new(right, bottom) * *scale;
                    (start + (parent.size() - size - start - end) * anchor).round()
                }
                None => Vec2::new(place.location.x, place.location.y),
            };
            rects.push(Rect::new(parent.min + offset, size));
        }
        rects
    }

    fn draw(&mut self, element: &Element, rect: Rect, renderer: &mut Renderer) {
        let style = &element.style;
        let radius = style.corner_radius * self.scale;
        let has_border = style.border_width > 0.0 && style.border_color.w > 0.0;
        let border = match has_border {
            true => (style.border_width * self.scale).round().max(1.0),
            false => 0.0,
        };
        if style.background.w > 0.0 && rect.size().min_element() > 0.0 {
            // The background must not shine through at the edge of the border.
            let inset = match style.border_color.w {
                1.0.. => border / 2.0,
                _ => 0.0,
            };
            let rect = rect.shrink(inset);
            self.canvas
                .rounded_rect(rect, radius - inset, style.background);
        }
        match &element.content {
            Content::Empty => {}
            &Content::Image(texture, tint) => self.image(rect, texture, tint),
            Content::Text(text, style) => self.text.draw(
                &TextKey::new(text.clone(), style, self.scale),
                rect.min,
                Some(rect.size().x),
                style.color,
                style.align,
                None,
                &mut self.canvas,
                renderer,
            ),
            Content::Line(line) => self.line(line, rect, renderer),
        }
        if has_border {
            self.canvas
                .rounded_border(rect, radius, border, style.border_color);
        }
    }

    /// Draws the inside of a text field.
    fn line(&mut self, line: &Line, rect: Rect, renderer: &mut Renderer) {
        const BLINK: Duration = Duration::from_millis(530);
        let key = TextKey::new(line.text.clone(), &line.style, self.scale);
        let thickness = (1.5 * self.scale).round().max(1.0);
        let cursor = line.cursor.map(|index| self.text.offset(&key, index));

        // Keeps the cursor visible without leaving space unused at the end.
        let mut scroll = 0.0;
        if let Some(editor) = self.interaction.editor()
            && editor.id == line.id
            && let Some(cursor) = cursor
        {
            let space = rect.size().x - thickness;
            let end = self.text.offset(&key, line.text.len()).max(cursor);
            scroll = editor
                .scroll
                .min((end - space).max(0.0))
                .max(cursor - space)
                .min(cursor)
                .round();
            editor.scroll = scroll;
        }

        // The cursor may be right at the edge.
        let clip = Rect {
            min: rect.min.floor(),
            max: rect.max.ceil(),
        };
        let origin = rect.min - Vec2::new(scroll, 0.0);
        let bar = |start: f32, width: f32, top: f32, bottom: f32| Rect {
            min: Vec2::new((origin.x + start).max(clip.min.x), rect.min.y + top),
            max: Vec2::new(
                (origin.x + start + width).min(clip.max.x),
                rect.min.y + bottom,
            ),
        };
        let height = rect.size().y;
        let marks = [
            (&line.selection, line.selection_color, 0.0),
            (&line.composed, line.style.color, height - thickness),
        ];
        for (range, color, top) in marks {
            if !range.is_empty() {
                for (start, width) in self.text.parts(&key, range.clone()) {
                    let bar = bar(start, width, top, height);
                    if bar.size().x > 0.0 {
                        self.canvas.rect(bar, color);
                    }
                }
            }
        }
        let (shown, style) = match &line.placeholder {
            Some((text, style)) => (&TextKey::new(text.clone(), style, self.scale), style),
            None => (&key, &line.style),
        };
        self.text.draw(
            shown,
            origin,
            None,
            style.color,
            Align::Start,
            Some(clip),
            &mut self.canvas,
            renderer,
        );
        if let Some(cursor) = cursor {
            let rect = bar(cursor.round(), thickness, 0.0, height);
            let blinks = self.last_edit.elapsed().as_millis() / BLINK.as_millis();
            if blinks.is_multiple_of(2) {
                self.canvas.rect(rect, line.style.color);
            }
            self.cursor = Some(rect);
        }
        let shown = ShownLine { key, rect, scroll };
        self.lines.insert(line.id, shown);
    }

    fn image(&mut self, rect: Rect, texture: TextureHandle, tint: Vec4) {
        self.canvas.image(rect, texture, tint);
    }
}

/// The closest element in a direction. Going past the last one leads back to the
/// one farthest behind.
fn neighbor(targets: &[&Target], current: Option<usize>, direction: Vec2) -> Option<usize> {
    let start = targets[current?].rect;
    // How far it is from one edge to the other, and how far aside. The latter is negative if
    // they overlap when seen from here.
    let distance = |i: &usize| {
        let rect = targets[*i].rect;
        let gap = (rect.min - start.max).max(start.min - rect.max);
        let beyond = match direction.max_element() > 0.0 {
            true => (rect.min - start.max).dot(direction),
            false => (start.min - rect.max).dot(direction.abs()),
        };
        let aside = gap.dot(direction.perp().abs());
        (beyond, aside)
    };
    // They may touch each other.
    let others = (0..targets.len()).filter(|i| Some(*i) != current);
    let ahead = others.clone().filter(|i| distance(i).0 > -1.0);
    // Prefer elements straight ahead.
    let cost = |i: &usize| match distance(i) {
        (beyond, aside) if aside < 0.0 => beyond,
        (beyond, aside) => beyond + 2.0 * aside + 10.0,
    };
    ahead
        .min_by(|a, b| cost(a).total_cmp(&cost(b)))
        .or_else(|| {
            // Start again on the other side.
            let size = |i: &usize| targets[*i].rect.size().dot(direction.abs());
            let length = start.size().dot(direction.abs());
            let behind = |i: &usize| -distance(i).0 - size(i) - length;
            let row = others.filter(|i| behind(i) > -1.0 && distance(i).1 < 0.0);
            row.min_by(|a, b| behind(b).total_cmp(&behind(a)))
        })
        .or(current)
}

/// Translates our style to that of the layout library, in pixels.
fn layout_style(style: &Style, scale: f32) -> taffy::Style {
    taffy::Style {
        display: taffy::Display::Flex,
        position: match style.anchor {
            Some(_) => taffy::Position::Absolute,
            None => taffy::Position::Relative,
        },
        size: layout::Size {
            width: length(style.width, scale),
            height: length(style.height, scale),
        },
        min_size: layout::Size {
            width: length(style.min_width, scale),
            height: layout::auto(),
        },
        max_size: layout::Size {
            width: length(style.max_width, scale),
            height: layout::auto(),
        },
        margin: edges(style.margin, scale),
        padding: edges(style.padding, scale),
        flex_grow: style.grow,
        flex_direction: match style.axis {
            Axis::Row => taffy::FlexDirection::Row,
            Axis::Column => taffy::FlexDirection::Column,
        },
        flex_wrap: match style.wrap {
            true => taffy::FlexWrap::Wrap,
            false => taffy::FlexWrap::NoWrap,
        },
        align_items: match style.align {
            Align::Start => taffy::AlignItems::FLEX_START,
            Align::Center => taffy::AlignItems::CENTER,
            Align::End => taffy::AlignItems::FLEX_END,
            Align::Stretch => taffy::AlignItems::STRETCH,
        },
        justify_content: match style.justify {
            Justify::Start => taffy::JustifyContent::FLEX_START,
            Justify::Center => taffy::JustifyContent::CENTER,
            Justify::End => taffy::JustifyContent::FLEX_END,
            Justify::SpaceBetween => taffy::JustifyContent::SPACE_BETWEEN,
        },
        gap: layout::Size {
            width: layout::length(style.gap * scale),
            height: layout::length(style.gap * scale),
        },
        ..Default::default()
    }
}

fn edges<T: layout::FromLength>(edges: Edges, scale: f32) -> layout::Rect<T> {
    layout::Rect {
        left: layout::length(edges.left * scale),
        top: layout::length(edges.top * scale),
        right: layout::length(edges.right * scale),
        bottom: layout::length(edges.bottom * scale),
    }
}

fn length<T: layout::FromLength + layout::FromPercent + layout::TaffyAuto>(
    length: Length,
    scale: f32,
) -> T {
    match length {
        Length::Auto => layout::auto(),
        Length::Points(points) => layout::length(points * scale),
        Length::Fraction(fraction) => layout::percent(fraction),
    }
}

#[cfg(test)]
mod tests;
