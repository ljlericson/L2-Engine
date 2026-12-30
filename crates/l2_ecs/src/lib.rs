//! L2-Engine's entity component system.
//!
//! A [`World`] holds entities, each a set of [`Component`] values. Entities
//! with the same set of component types share an *archetype*, which stores each
//! type in its own contiguous array, so queries iterate over plain slices.
//! The cost is that adding or removing components moves an entity's data.
//!
//! Systems are ordinary functions that take a world and query it:
//!
//! ```
//! use l2_ecs::{Component, World};
//!
//! struct Position(f32);
//! impl Component for Position {}
//! struct Velocity(f32);
//! impl Component for Velocity {}
//!
//! fn movement(world: &World, dt: f32) {
//!     for (position, velocity) in world.query::<(&mut Position, &Velocity)>().iter() {
//!         position.0 += velocity.0 * dt;
//!     }
//! }
//!
//! let mut world = World::new();
//! let entity = world.spawn((Position(0.0), Velocity(2.0)));
//! movement(&world, 0.5);
//! assert_eq!(world.get::<Position>(entity).unwrap().0, 1.0);
//! ```
//!
//! # Borrowing
//!
//! Reading and writing component values needs only `&World`, so several queries
//! can be alive at once. As with `RefCell`, conflicts are found at run time:
//! accessing a component type while it is being written elsewhere panics if both
//! accesses touch the same archetype. Spawning, despawning, inserting and
//! removing need `&mut World`; use [`Commands`] to request them mid-query.

#![forbid(unsafe_code)]

mod archetype;
mod bundle;
mod commands;
mod entity;
mod query;
mod world;

pub use bundle::Bundle;
pub use commands::Commands;
pub use entity::{Entity, NoSuchEntity};
pub use query::{Filter, Query, QueryBorrow, QueryIter, With, Without};
pub use world::{Ref, RefMut, World};

/// Data that can be attached to an entity.
///
/// This is implemented by hand (`impl Component for Health {}`) so that a value
/// of the wrong type, such as a bare `f32`, cannot be attached by accident.
pub trait Component: Send + Sync + 'static {}
