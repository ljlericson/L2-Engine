use l2_render::{GpuContext, wgpu};

use super::*;
use crate::{Anchor, Response};

struct Harness {
    interface: Interface,
    renderer: Renderer,
    scale: f32,
}

impl Harness {
    fn new() -> Self {
        let gpu = GpuContext::headless().expect("these tests need a graphics adapter");
        Self {
            interface: Interface::new(),
            renderer: Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb),
            scale: 1.0,
        }
    }

    fn frame<R>(&mut self, describe: impl FnOnce(&mut Ui) -> R) -> R {
        let size = Vec2::new(400.0, 300.0);
        let mut ui = self.interface.start(size, self.scale);
        let result = describe(&mut ui);
        self.interface.finish(ui, &mut self.renderer);
        result
    }

    /// Where elements end up. The function returns their ids.
    fn rects<const N: usize>(&mut self, describe: impl FnOnce(&mut Ui) -> [Id; N]) -> [Rect; N] {
        let ids = self.frame(describe);
        ids.map(|id| self.interface.interaction.rects[&id])
    }

    fn click(&mut self, x: f32, y: f32) {
        self.interface.pointer_moved(Vec2::new(x, y));
        self.interface.pointer_pressed();
        self.interface.pointer_released();
    }
}

fn block(ui: &mut Ui, key: &str, style: Style) -> Id {
    let id = ui.id(key);
    ui.interactive(id, style, |_| {});
    id
}

fn sized(width: f32, height: f32) -> Style {
    Style {
        width: width.into(),
        height: height.into(),
        ..Default::default()
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(Vec2::new(x, y), Vec2::new(width, height))
}

#[test]
fn rows_and_columns_share_their_space() {
    let mut harness = Harness::new();
    let rects = harness.rects(|ui| {
        let row = Style {
            width: Length::Fraction(1.0),
            padding: Edges::all(10.0),
            ..Style::row(20.0)
        };
        ui.container(row, |ui| {
            let filling = Style {
                grow: 1.0,
                ..sized(0.0, 30.0)
            };
            [
                block(ui, "a", sized(50.0, 10.0)),
                block(ui, "b", filling),
                block(ui, "c", sized(50.0, 30.0)),
            ]
        })
    });
    let expected = [
        rect(10.0, 20.0, 50.0, 10.0),
        rect(80.0, 10.0, 240.0, 30.0),
        rect(340.0, 10.0, 50.0, 30.0),
    ];
    assert_eq!(rects, expected);
}

#[test]
fn anchors_attach_to_the_parent_at_any_scale() {
    let mut harness = Harness::new();
    for scale in [1.0, 2.0] {
        harness.scale = scale;
        let anchored = |anchor| Style {
            anchor: Some(anchor),
            margin: Edges::all(10.0),
            ..sized(40.0, 20.0)
        };
        let rects = harness.rects(|ui| {
            [
                block(ui, "a", anchored(Anchor::TOP_LEFT)),
                block(ui, "b", anchored(Anchor::BOTTOM_RIGHT)),
                block(ui, "c", anchored(Anchor::CENTER)),
            ]
        });
        let size = Vec2::new(40.0, 20.0) * scale;
        let screen = Vec2::new(400.0, 300.0);
        let expected = [
            Rect::new(Vec2::splat(10.0 * scale), size),
            Rect::new(screen - 10.0 * scale - size, size),
            Rect::centered(screen / 2.0, size),
        ];
        assert_eq!(rects, expected);
    }
}

#[test]
fn text_decides_the_size_and_breaks_lines_between_words() {
    let mut harness = Harness::new();
    let [short, long, narrow, word] = harness.rects(|ui| {
        let mut labeled = |key, max_width: Length, text: &str| {
            let id = ui.id(key);
            let style = Style {
                max_width,
                ..Default::default()
            };
            ui.interactive(id, style, |ui| ui.label(text));
            id
        };
        [
            labeled("a", Length::Auto, "Hello"),
            labeled("b", Length::Auto, "Hello Hello"),
            labeled("c", 60.0.into(), "Hello Hello"),
            labeled("d", 60.0.into(), "Extraordinarily"),
        ]
    });
    let line = short.size().y;
    assert!((16.0..30.0).contains(&line), "{line}");
    assert!((30.0..60.0).contains(&short.size().x), "{short:?}");
    assert!(long.size().x > 2.0 * short.size().x - 2.0);
    assert_eq!(long.size().y, line);
    assert_eq!(narrow.size().y, 2.0 * line);
    assert_eq!(word.size().y, line);
}

#[test]
fn a_click_needs_a_press_and_a_release_on_the_same_button() {
    let mut harness = Harness::new();
    let buttons = |ui: &mut Ui| [ui.button("One"), ui.button("Two")];
    harness.frame(buttons);
    let inside_two = 50.0;

    harness.click(20.0, 10.0);
    assert_eq!(harness.frame(buttons), [true, false]);
    assert_eq!(harness.frame(buttons), [false, false]);

    harness.interface.pointer_pressed();
    assert_eq!(harness.frame(buttons), [false, false]);
    harness.interface.pointer_moved(Vec2::new(20.0, inside_two));
    harness.interface.pointer_released();
    assert_eq!(harness.frame(buttons), [false, false]);

    harness.click(20.0, inside_two);
    assert_eq!(harness.frame(buttons), [false, true]);
    harness.click(300.0, 200.0);
    assert_eq!(harness.frame(buttons), [false, false]);
}

#[test]
fn equal_labels_are_different_buttons() {
    let mut harness = Harness::new();
    let buttons = |ui: &mut Ui| {
        let first = ui.button("Buy");
        let second = ui.button("Buy");
        let third = ui.scope("shop", |ui| ui.button("Buy"));
        [first, second, third]
    };
    harness.frame(buttons);
    harness.click(20.0, 50.0);
    assert_eq!(harness.frame(buttons), [false, true, false]);
    harness.click(20.0, 90.0);
    assert_eq!(harness.frame(buttons), [false, false, true]);
}

#[test]
fn only_elements_that_want_it_keep_the_pointer_from_the_game() {
    let mut harness = Harness::new();
    let describe = |ui: &mut Ui| {
        ui.container(sized(400.0, 100.0), |ui| ui.label("Score"));
        let panel = Style {
            blocks_clicks: true,
            ..sized(400.0, 100.0)
        };
        ui.container(panel, |_| {});
    };
    harness.frame(describe);
    for (y, wanted) in [(50.0, false), (150.0, true), (250.0, false)] {
        harness.interface.pointer_moved(Vec2::new(5.0, y));
        assert_eq!(harness.interface.wants_pointer(), wanted, "at {y}");
    }
    harness.interface.pointer_moved(Vec2::new(5.0, 150.0));
    harness.interface.pointer_left();
    assert!(!harness.interface.wants_pointer());
}

#[test]
fn a_modal_puts_everything_else_out_of_reach() {
    let mut harness = Harness::new();
    let mut results = Vec::new();
    for open in [true, false] {
        let describe = |ui: &mut Ui| {
            // The modal comes first but still covers the button.
            if open {
                ui.modal(Style::default(), |_| {});
            }
            ui.button("Behind")
        };
        harness.frame(describe);
        harness.click(20.0, 10.0);
        assert!(harness.interface.wants_pointer());
        results.push(harness.frame(describe));
        harness.interface.pointer_moved(Vec2::new(300.0, 200.0));
        assert_eq!(harness.interface.wants_pointer(), open);
    }
    assert_eq!(results, [false, true]);
}

#[test]
fn sliders_follow_the_pointer_and_stay_in_range() {
    let mut harness = Harness::new();
    let mut value = 5.0;
    let mut frame = |harness: &mut Harness| {
        let changed = harness.frame(|ui| ui.slider("s", &mut value, 0.0..=8.0));
        (changed, value)
    };
    assert_eq!(frame(&mut harness), (false, 5.0));
    harness.interface.pointer_moved(Vec2::new(100.0, 12.0));
    assert_eq!(frame(&mut harness), (false, 5.0));
    harness.interface.pointer_pressed();
    assert_eq!(frame(&mut harness), (true, 2.0));
    assert_eq!(frame(&mut harness), (false, 2.0));
    // Leaving the element does not end dragging.
    harness.interface.pointer_moved(Vec2::new(999.0, 200.0));
    assert!(harness.interface.wants_pointer());
    assert_eq!(frame(&mut harness), (true, 8.0));
    harness.interface.pointer_released();
    harness.interface.pointer_moved(Vec2::new(0.0, 12.0));
    assert_eq!(frame(&mut harness), (false, 8.0));
}

#[test]
fn the_keyboard_works_in_modals_only() {
    let mut harness = Harness::new();
    let mut value = 0.5;
    let mut frame = |harness: &mut Harness, modal: bool| {
        harness.frame(|ui| {
            let mut contents = |ui: &mut Ui| {
                let up = ui.button("Up");
                ui.slider("s", &mut value, 0.0..=1.0);
                (up, ui.button("Down"), value)
            };
            match modal {
                true => ui.modal(Style::default(), contents),
                false => contents(ui),
            }
        })
    };
    use Navigation::*;
    frame(&mut harness, false);
    assert!(!harness.interface.navigate(Down));
    assert!(!harness.interface.navigate(Confirm));
    assert_eq!(frame(&mut harness, true), (false, false, 0.5));

    // Nothing is selected yet.
    assert!(harness.interface.navigate(Confirm));
    assert_eq!(frame(&mut harness, true), (false, false, 0.5));
    for key in [Down, Confirm] {
        assert!(harness.interface.navigate(key));
    }
    assert_eq!(frame(&mut harness, true), (true, false, 0.5));
    for key in [Down, Right, Right, Left, Right] {
        harness.interface.navigate(key);
    }
    let (_, _, value) = frame(&mut harness, true);
    assert!((value - 0.6).abs() < 1e-6, "{value}");
    for key in [Next, Confirm] {
        harness.interface.navigate(key);
    }
    assert!(frame(&mut harness, true).1);
    // Going down from the last one leads to the first.
    for key in [Down, Confirm] {
        harness.interface.navigate(key);
    }
    assert!(frame(&mut harness, true).0);
    // The pointer takes over.
    harness.interface.pointer_moved(Vec2::new(300.0, 250.0));
    harness.interface.navigate(Confirm);
    assert!(!frame(&mut harness, true).0);
}

#[test]
fn directions_lead_to_what_is_there() {
    use Navigation::*;
    let mut harness = Harness::new();
    // Narrow buttons above wide ones, so that the centers are not above each other.
    let frame = |harness: &mut Harness| -> Option<usize> {
        harness.frame(|ui| {
            let mut focused = None;
            ui.modal(Style::default(), |ui| {
                for (row, count, width) in [(0, 3, 30.0), (3, 2, 90.0)] {
                    ui.container(Style::row(5.0), |ui| {
                        for i in row..row + count {
                            let id = ui.id(i);
                            ui.interactive(id, sized(width, 20.0), |_| {});
                            if ui.response(id).focused {
                                focused = Some(i);
                            }
                        }
                    });
                }
            });
            focused
        })
    };
    frame(&mut harness);
    harness.interface.select_any();
    assert_eq!(frame(&mut harness), Some(0));
    for (direction, expected) in [
        (Down, 3),
        (Right, 4),
        (Right, 3),
        (Left, 4),
        (Up, 2),
        (Right, 0),
        (Up, 3),
    ] {
        harness.interface.navigate(direction);
        assert_eq!(frame(&mut harness), Some(expected), "{direction:?}");
    }
    // This keeps what is selected.
    harness.interface.select_any();
    assert_eq!(frame(&mut harness), Some(3));
}

#[test]
fn elements_that_disappear_are_let_go() {
    let mut harness = Harness::new();
    let response = |harness: &mut Harness, shown: bool| -> Response {
        harness.frame(|ui| {
            let id = ui.id("a");
            if shown {
                ui.interactive(id, sized(50.0, 50.0), |_| {});
            }
            ui.response(id)
        })
    };
    response(&mut harness, true);
    harness.interface.pointer_moved(Vec2::new(25.0, 10.0));
    harness.interface.pointer_pressed();
    let held = response(&mut harness, true);
    assert!(held.held && held.hovered);
    assert_eq!(held.pointer, Some(Vec2::new(0.5, 0.2)));
    response(&mut harness, false);
    assert!(!harness.interface.wants_pointer());
    response(&mut harness, true);
    harness.interface.pointer_released();
    assert!(!response(&mut harness, true).clicked);
}

#[test]
fn only_fonts_can_be_added() {
    let mut interface = Interface::new();
    assert_eq!(interface.add_font(b"not a font".to_vec()), None);
    let bold = include_bytes!("../../fonts/OpenSans-Semibold.ttf");
    // The family is already there.
    assert_eq!(interface.add_font(bold.to_vec()), Some(Font::default()));
}
