//! User interfaces for games: menus and information on top of the scene.
//!
//! The game describes the whole interface again every frame, using a [`Ui`]:
//!
//! ```
//! # use l2_ui::{Anchor, Style, Ui};
//! fn menu(ui: &mut Ui, volume: &mut f32) -> bool {
//!     let style = Style {
//!         anchor: Some(Anchor::CENTER),
//!         ..ui.theme.panel
//!     };
//!     ui.container(style, |ui| {
//!         ui.label("Volume");
//!         ui.slider("volume", volume, 0.0..=1.0);
//!         ui.button("Play")
//!     })
//! }
//! ```
//!
//! There are no objects to keep up to date: what is not described is gone. An
//! [`Interface`] remembers what has to last longer, such as which button is held.
//! It lays out the elements, draws them on a canvas and handles input.
//!
//! Players can write into a [text field](Ui::text_field). The text itself belongs to the
//! game; the interface only knows where the cursor is. Until the player is finished, the
//! whole keyboard is for the field.
//!
//! Lengths are in points, which are one pixel large on ordinary screens and more
//! on dense ones. Colors are linear, like everywhere else; see [`srgb`].

mod atlas;
mod edit;
mod interface;
mod style;
mod text;
mod ui;
mod widgets;

pub use edit::{Edit, Motion};
pub use interface::{Interface, Navigation};
pub use style::{Align, Anchor, Axis, Edges, Font, Justify, Length, Style, TextStyle, Theme, srgb};
pub use ui::{Id, Response, Ui};
pub use widgets::{FieldResponse, TextField};
