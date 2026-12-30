use std::{
    any::{Any, TypeId, type_name},
    collections::HashMap,
    sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError},
};

use crate::{Component, Entity};

/// All components of one type in an archetype.
///
/// The lock is only ever *tried*, never waited on: it serves to detect
/// conflicting borrows, like a `RefCell` that can be shared between threads.
/// A panic while a column is borrowed poisons the lock, which is ignored because
/// component values have no invariants for the ECS to protect.
type TypedColumn<T> = RwLock<Vec<T>>;

/// A [`TypedColumn`] whose component type is not known statically.
pub trait Column: Any + Send + Sync {
    fn new_empty(&self) -> Box<dyn Column>;
    fn component_type(&self) -> TypeId;
    fn swap_remove(&mut self, row: usize);
    /// Moves a value to the end of `target`, which must have the same type.
    fn move_row(&mut self, row: usize, target: &mut dyn Column);
}

impl<T: Component> Column for TypedColumn<T> {
    fn new_empty(&self) -> Box<dyn Column> {
        new_column::<T>()
    }

    fn component_type(&self) -> TypeId {
        TypeId::of::<T>()
    }

    fn swap_remove(&mut self, row: usize) {
        values_mut(self).swap_remove(row);
    }

    fn move_row(&mut self, row: usize, target: &mut dyn Column) {
        let value = values_mut(self).swap_remove(row);
        downcast_mut::<T>(target).push(value);
    }
}

pub(crate) fn new_column<T: Component>() -> Box<dyn Column> {
    Box::new(TypedColumn::<T>::default())
}

fn values_mut<T>(column: &mut TypedColumn<T>) -> &mut Vec<T> {
    column.get_mut().unwrap_or_else(PoisonError::into_inner)
}

fn downcast_mut<T: Component>(column: &mut dyn Column) -> &mut Vec<T> {
    let column: &mut dyn Any = column;
    values_mut::<T>(column.downcast_mut().expect("column type mismatch"))
}

/// Stores all entities that have exactly the same set of component types.
///
/// Row `i` of every column belongs to `entities[i]`.
pub struct Archetype {
    /// Sorted; `columns[i]` holds the components of type `types[i]`.
    types: Box<[TypeId]>,
    columns: Vec<Box<dyn Column>>,
    pub(crate) entities: Vec<Entity>,
    /// The archetype reached by inserting a bundle type, by the bundle's id.
    pub(crate) after_insert: HashMap<TypeId, usize>,
    /// The archetype reached by removing a component type.
    pub(crate) after_remove: HashMap<TypeId, usize>,
}

impl Archetype {
    /// Creates an archetype from empty columns. Repeated types are merged.
    pub(crate) fn new(mut columns: Vec<Box<dyn Column>>) -> Self {
        columns.sort_by_key(|column| column.component_type());
        columns.dedup_by_key(|column| column.component_type());
        Self {
            types: columns.iter().map(|c| c.component_type()).collect(),
            columns,
            entities: Vec::new(),
            after_insert: HashMap::new(),
            after_remove: HashMap::new(),
        }
    }

    pub(crate) fn types(&self) -> &[TypeId] {
        &self.types
    }

    /// Creates empty columns with this archetype's component types.
    pub(crate) fn empty_columns(&self) -> impl Iterator<Item = Box<dyn Column>> {
        self.columns.iter().map(|column| column.new_empty())
    }

    pub(crate) fn has<T: Component>(&self) -> bool {
        self.position(TypeId::of::<T>()).is_some()
    }

    fn position(&self, component: TypeId) -> Option<usize> {
        self.types.binary_search(&component).ok()
    }

    fn column<T: Component>(&self) -> Option<&TypedColumn<T>> {
        let column: &dyn Any = &*self.columns[self.position(TypeId::of::<T>())?];
        column.downcast_ref()
    }

    /// Borrows a column for reading, or returns `None` if there is none.
    #[track_caller]
    pub(crate) fn read<T: Component>(&self) -> Option<RwLockReadGuard<'_, Vec<T>>> {
        match self.column::<T>()?.try_read() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(TryLockError::WouldBlock) => {
                panic!("cannot read {}: it is being written", type_name::<T>())
            }
        }
    }

    /// Borrows a column for writing, or returns `None` if there is none.
    #[track_caller]
    pub(crate) fn write<T: Component>(&self) -> Option<RwLockWriteGuard<'_, Vec<T>>> {
        match self.column::<T>()?.try_write() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(TryLockError::WouldBlock) => {
                panic!("cannot write {}: it is already in use", type_name::<T>())
            }
        }
    }

    /// Stores a component at `row`, which is either occupied (the old value is
    /// replaced) or the next free row.
    pub(crate) fn put<T: Component>(&mut self, row: usize, value: T) {
        let column = self
            .position(TypeId::of::<T>())
            .expect("archetype lacks a component of the bundle");
        let values = downcast_mut::<T>(&mut *self.columns[column]);
        match values.get_mut(row) {
            Some(slot) => *slot = value,
            None => {
                debug_assert_eq!(row, values.len());
                values.push(value);
            }
        }
    }

    /// Removes a row, dropping its components. The last row takes its place.
    pub(crate) fn swap_remove(&mut self, row: usize) {
        self.entities.swap_remove(row);
        for column in &mut self.columns {
            column.swap_remove(row);
        }
    }

    /// Moves a row to the end of `target`, which must have all component types
    /// of this archetype. The last row takes its place.
    pub(crate) fn move_row(&mut self, row: usize, target: &mut Archetype) {
        self.move_row_except(row, target, None);
    }

    /// Like [`move_row`](Self::move_row) for a `target` that lacks only `T`,
    /// whose value is returned.
    pub(crate) fn move_row_without<T: Component>(
        &mut self,
        row: usize,
        target: &mut Archetype,
    ) -> T {
        let removed = self
            .position(TypeId::of::<T>())
            .expect("archetype lacks the removed component");
        self.move_row_except(row, target, Some(removed));
        downcast_mut::<T>(&mut *self.columns[removed]).swap_remove(row)
    }

    fn move_row_except(&mut self, row: usize, target: &mut Archetype, skip: Option<usize>) {
        target.entities.push(self.entities.swap_remove(row));
        for (i, column) in self.columns.iter_mut().enumerate() {
            if Some(i) != skip {
                let to = target
                    .position(self.types[i])
                    .expect("target archetype lacks a moved component");
                column.move_row(row, &mut *target.columns[to]);
            }
        }
    }
}
