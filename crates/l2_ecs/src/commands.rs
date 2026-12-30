use std::fmt;

use crate::{Bundle, Component, Entity, World};

/// A list of changes to make to a world later.
///
/// Structural changes need `&mut World`, which is not available while a query is
/// alive. Record them here during the query and [`apply`](Self::apply) them after.
///
/// Commands for entities that no longer exist by then are skipped, since two
/// systems may well decide to despawn the same entity.
#[derive(Default)]
pub struct Commands {
    queue: Vec<Box<dyn FnOnce(&mut World) + Send>>,
}

impl fmt::Debug for Commands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Commands({} queued)", self.queue.len())
    }
}

impl Commands {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues an arbitrary change, for anything the other methods don't cover.
    pub fn queue(&mut self, command: impl FnOnce(&mut World) + Send + 'static) {
        self.queue.push(Box::new(command));
    }

    pub fn spawn(&mut self, bundle: impl Bundle) {
        self.queue(|world| {
            world.spawn(bundle);
        });
    }

    pub fn despawn(&mut self, entity: Entity) {
        self.queue(move |world| {
            let _ = world.despawn(entity);
        });
    }

    pub fn insert(&mut self, entity: Entity, bundle: impl Bundle) {
        self.queue(move |world| {
            let _ = world.insert(entity, bundle);
        });
    }

    pub fn remove<T: Component>(&mut self, entity: Entity) {
        self.queue(move |world| {
            world.remove::<T>(entity);
        });
    }

    /// Runs the queued commands in the order they were added.
    pub fn apply(self, world: &mut World) {
        for command in self.queue {
            command(world);
        }
    }
}
