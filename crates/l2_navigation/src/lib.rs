//! Finds ways for people through a world that they can only walk in.
//!
//! The world is divided into a [`Grid`] of small square columns. For each of them, the grid
//! knows the heights at which someone can stand, so there can be several floors above each
//! other. Someone can walk from one column to the next if the floors there are about equally
//! high. Everything else follows from that: stairs and ramps work, walls and cliffs do not.
//!
//! This does not know anything about physics. A [`Space`] says where the floors are, and
//! the grid only asks when a [`Tile`] is built, so that searches are fast:
//!
//! ```
//! use glam::Vec3;
//! use l2_navigation::{Grid, GridSettings, Space, Tile, TileId};
//!
//! /// A floor with a hole in it.
//! struct Floor;
//!
//! impl Space for Floor {
//!     fn floors(&mut self, x: f32, z: f32, floors: &mut Vec<f32>) {
//!         if (x - 3.0).hypot(z - 3.0) > 1.5 {
//!             floors.push(0.0);
//!         }
//!     }
//! }
//!
//! let mut grid = Grid::new(GridSettings::default());
//! let id = TileId { x: 0, z: 0 };
//! let tile = Tile::build(id, grid.settings(), &mut Floor);
//! grid.insert(tile);
//!
//! let path = grid.find_path(Vec3::new(1.0, 0.0, 1.0), Vec3::new(5.0, 0.0, 5.0), &[]);
//! let path = path.unwrap();
//! assert!(path.complete);
//! // Around the hole.
//! assert!(path.length() > 32f32.sqrt());
//! ```

mod grid;
mod search;
#[cfg(test)]
mod tests;

pub use grid::{Grid, GridSettings, Space, Tile, TileBuilder, TileId};
pub use search::{Disc, Path};
