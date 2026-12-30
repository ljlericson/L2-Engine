use std::{
    any::TypeId,
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::{RwLockReadGuard, RwLockWriteGuard},
};

use crate::{
    Bundle, Component, Entity, Filter, NoSuchEntity, Query, QueryBorrow,
    archetype::{Archetype, Column},
    entity::{Entities, Location},
};

/// The archetype without components, which always exists.
const EMPTY: usize = 0;

/// A collection of entities and their components.
pub struct World {
    entities: Entities,
    archetypes: Vec<Archetype>,
    /// Finds archetypes by their sorted component types.
    by_types: HashMap<Box<[TypeId]>, usize>,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub fn new() -> Self {
        let mut world = Self {
            entities: Entities::default(),
            archetypes: Vec::new(),
            by_types: HashMap::new(),
        };
        let empty = world.archetype_with(Vec::new());
        debug_assert_eq!(empty, EMPTY);
        world
    }

    /// Creates an entity with the given components.
    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> Entity {
        let index = self.archetype_after_insert::<B>(EMPTY);
        let archetype = &mut self.archetypes[index];
        let row = archetype.entities.len();
        let entity = self.entities.insert(Location {
            archetype: index,
            row,
        });
        archetype.entities.push(entity);
        bundle.put(archetype, row);
        entity
    }

    /// Removes an entity and drops its components.
    pub fn despawn(&mut self, entity: Entity) -> Result<(), NoSuchEntity> {
        let location = self.entities.remove(entity).ok_or(NoSuchEntity(entity))?;
        self.archetypes[location.archetype].swap_remove(location.row);
        self.relocate_row(location);
        Ok(())
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.entities.get(entity).is_some()
    }

    /// Adds components to an entity, replacing any it already has.
    pub fn insert<B: Bundle>(&mut self, entity: Entity, bundle: B) -> Result<(), NoSuchEntity> {
        let from = self.entities.get(entity).ok_or(NoSuchEntity(entity))?;
        let mut to = from;
        to.archetype = self.archetype_after_insert::<B>(from.archetype);
        if to.archetype != from.archetype {
            let [source, target] = self.archetype_pair(from.archetype, to.archetype);
            to.row = target.entities.len();
            source.move_row(from.row, target);
            self.entities.set(entity, to);
            self.relocate_row(from);
        }
        bundle.put(&mut self.archetypes[to.archetype], to.row);
        Ok(())
    }

    /// Removes a component from an entity and returns it, or `None` if the
    /// entity does not exist or lacks the component.
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        let from = self.entities.get(entity)?;
        if !self.archetypes[from.archetype].has::<T>() {
            return None;
        }
        let archetype = self.archetype_after_remove::<T>(from.archetype);
        let [source, target] = self.archetype_pair(from.archetype, archetype);
        let row = target.entities.len();
        let value = source.move_row_without::<T>(from.row, target);
        self.entities.set(entity, Location { archetype, row });
        self.relocate_row(from);
        Some(value)
    }

    /// Borrows one component of an entity, or returns `None` if the entity does
    /// not exist or lacks it.
    ///
    /// # Panics
    ///
    /// If the component type is being written in the same archetype. While the
    /// result is alive it counts as reading that type.
    #[track_caller]
    pub fn get<T: Component>(&self, entity: Entity) -> Option<Ref<'_, T>> {
        let Location { archetype, row } = self.entities.get(entity)?;
        let column = self.archetypes[archetype].read()?;
        Some(Ref { column, row })
    }

    /// Mutably borrows one component of an entity, or returns `None` if the
    /// entity does not exist or lacks it.
    ///
    /// # Panics
    ///
    /// If the component type is in use in the same archetype. While the result
    /// is alive it counts as writing that type.
    #[track_caller]
    pub fn get_mut<T: Component>(&self, entity: Entity) -> Option<RefMut<'_, T>> {
        let Location { archetype, row } = self.entities.get(entity)?;
        let column = self.archetypes[archetype].write()?;
        Some(RefMut { column, row })
    }

    /// Borrows the components `Q` of every entity that has them all.
    ///
    /// # Panics
    ///
    /// If this conflicts with a borrow that is still alive.
    #[track_caller]
    pub fn query<Q: Query>(&self) -> QueryBorrow<'_, Q> {
        self.query_filtered::<Q, ()>()
    }

    /// Like [`query`](Self::query), but only for entities that match a filter
    /// such as [`With<Player>`](crate::With).
    #[track_caller]
    pub fn query_filtered<Q: Query, F: Filter>(&self) -> QueryBorrow<'_, Q> {
        QueryBorrow::new::<F>(&self.entities, &self.archetypes)
    }

    /// Corrects the location of the entity that filled a just vacated row.
    fn relocate_row(&mut self, vacated: Location) {
        let archetype = &self.archetypes[vacated.archetype];
        if let Some(&moved) = archetype.entities.get(vacated.row) {
            self.entities.set(moved, vacated);
        }
    }

    fn archetype_pair(&mut self, a: usize, b: usize) -> [&mut Archetype; 2] {
        self.archetypes
            .get_disjoint_mut([a, b])
            .expect("archetypes must be distinct")
    }

    fn archetype_after_insert<B: Bundle>(&mut self, from: usize) -> usize {
        let bundle = TypeId::of::<B>();
        if let Some(&target) = self.archetypes[from].after_insert.get(&bundle) {
            return target;
        }
        let mut columns: Vec<_> = self.archetypes[from].empty_columns().collect();
        B::columns(&mut columns);
        let target = self.archetype_with(columns);
        self.archetypes[from].after_insert.insert(bundle, target);
        target
    }

    fn archetype_after_remove<T: Component>(&mut self, from: usize) -> usize {
        let removed = TypeId::of::<T>();
        if let Some(&target) = self.archetypes[from].after_remove.get(&removed) {
            return target;
        }
        let columns = self.archetypes[from]
            .empty_columns()
            .filter(|column| column.component_type() != removed)
            .collect();
        let target = self.archetype_with(columns);
        self.archetypes[from].after_remove.insert(removed, target);
        target
    }

    /// Finds or creates the archetype with the types of the given empty columns.
    fn archetype_with(&mut self, columns: Vec<Box<dyn Column>>) -> usize {
        let archetype = Archetype::new(columns);
        if let Some(&existing) = self.by_types.get(archetype.types()) {
            return existing;
        }
        let index = self.archetypes.len();
        self.by_types.insert(archetype.types().into(), index);
        self.archetypes.push(archetype);
        index
    }
}

/// A shared borrow of one component. See [`World::get`].
pub struct Ref<'w, T> {
    column: RwLockReadGuard<'w, Vec<T>>,
    row: usize,
}

impl<T> Deref for Ref<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.column[self.row]
    }
}

/// An exclusive borrow of one component. See [`World::get_mut`].
pub struct RefMut<'w, T> {
    column: RwLockWriteGuard<'w, Vec<T>>,
    row: usize,
}

impl<T> Deref for RefMut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.column[self.row]
    }
}

impl<T> DerefMut for RefMut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.column[self.row]
    }
}
