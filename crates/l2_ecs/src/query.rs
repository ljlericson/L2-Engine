use std::{
    iter::Copied,
    marker::PhantomData,
    slice,
    sync::{RwLockReadGuard, RwLockWriteGuard},
};

use crate::{Component, Entity, archetype::Archetype, entity::Entities};

/// What to fetch for each entity:
///
/// - `&T` or `&mut T`: a component. Entities without it are skipped.
/// - `Option<Q>`: `Q` if the entity has it, without skipping the entity.
/// - [`Entity`]: the entity's id.
/// - A tuple of these.
pub trait Query {
    /// The result for one entity.
    type Item<'q>;
    /// Keeps the columns of one archetype borrowed.
    #[doc(hidden)]
    type Guard<'w>;
    #[doc(hidden)]
    type Iter<'q>: Iterator<Item = Self::Item<'q>>;

    #[doc(hidden)]
    fn matches(archetype: &Archetype) -> bool;
    /// Borrows the columns of an archetype that matches.
    #[doc(hidden)]
    #[track_caller]
    fn borrow(archetype: &Archetype) -> Self::Guard<'_>;
    #[doc(hidden)]
    fn iter<'q>(guard: &'q mut Self::Guard<'_>) -> Self::Iter<'q>;
    #[doc(hidden)]
    fn get<'q>(guard: &'q mut Self::Guard<'_>, row: usize) -> Self::Item<'q>;
}

impl<T: Component> Query for &T {
    type Item<'q> = &'q T;
    type Guard<'w> = RwLockReadGuard<'w, Vec<T>>;
    type Iter<'q> = slice::Iter<'q, T>;

    fn matches(archetype: &Archetype) -> bool {
        archetype.has::<T>()
    }

    #[track_caller]
    fn borrow(archetype: &Archetype) -> Self::Guard<'_> {
        archetype.read().expect("archetype was checked to match")
    }

    fn iter<'q>(guard: &'q mut Self::Guard<'_>) -> Self::Iter<'q> {
        guard.iter()
    }

    fn get<'q>(guard: &'q mut Self::Guard<'_>, row: usize) -> Self::Item<'q> {
        &guard[row]
    }
}

impl<T: Component> Query for &mut T {
    type Item<'q> = &'q mut T;
    type Guard<'w> = RwLockWriteGuard<'w, Vec<T>>;
    type Iter<'q> = slice::IterMut<'q, T>;

    fn matches(archetype: &Archetype) -> bool {
        archetype.has::<T>()
    }

    #[track_caller]
    fn borrow(archetype: &Archetype) -> Self::Guard<'_> {
        archetype.write().expect("archetype was checked to match")
    }

    fn iter<'q>(guard: &'q mut Self::Guard<'_>) -> Self::Iter<'q> {
        guard.iter_mut()
    }

    fn get<'q>(guard: &'q mut Self::Guard<'_>, row: usize) -> Self::Item<'q> {
        &mut guard[row]
    }
}

impl Query for Entity {
    type Item<'q> = Entity;
    type Guard<'w> = &'w [Entity];
    type Iter<'q> = Copied<slice::Iter<'q, Entity>>;

    fn matches(_: &Archetype) -> bool {
        true
    }

    fn borrow(archetype: &Archetype) -> Self::Guard<'_> {
        &archetype.entities
    }

    fn iter<'q>(guard: &'q mut Self::Guard<'_>) -> Self::Iter<'q> {
        guard.iter().copied()
    }

    fn get<'q>(guard: &'q mut Self::Guard<'_>, row: usize) -> Self::Item<'q> {
        guard[row]
    }
}

impl<Q: Query> Query for Option<Q> {
    type Item<'q> = Option<Q::Item<'q>>;
    type Guard<'w> = OptionGuard<Q::Guard<'w>>;
    type Iter<'q> = OptionIter<Q::Iter<'q>>;

    fn matches(_: &Archetype) -> bool {
        true
    }

    #[track_caller]
    fn borrow(archetype: &Archetype) -> Self::Guard<'_> {
        if Q::matches(archetype) {
            OptionGuard::Some(Q::borrow(archetype))
        } else {
            OptionGuard::None {
                rows: archetype.entities.len(),
            }
        }
    }

    fn iter<'q>(guard: &'q mut Self::Guard<'_>) -> Self::Iter<'q> {
        match guard {
            OptionGuard::Some(guard) => OptionIter::Some(Q::iter(guard)),
            OptionGuard::None { rows } => OptionIter::None { remaining: *rows },
        }
    }

    fn get<'q>(guard: &'q mut Self::Guard<'_>, row: usize) -> Self::Item<'q> {
        match guard {
            OptionGuard::Some(guard) => Some(Q::get(guard, row)),
            OptionGuard::None { .. } => None,
        }
    }
}

#[doc(hidden)]
pub enum OptionGuard<G> {
    Some(G),
    None { rows: usize },
}

/// Yields `None` once per row for archetypes that lack the component.
#[doc(hidden)]
pub enum OptionIter<I> {
    Some(I),
    None { remaining: usize },
}

impl<I: Iterator> Iterator for OptionIter<I> {
    type Item = Option<I::Item>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Some(iter) => iter.next().map(Some),
            Self::None { remaining } => {
                *remaining = remaining.checked_sub(1)?;
                Some(None)
            }
        }
    }
}

/// Advances several iterators of equal length together.
#[doc(hidden)]
pub struct TupleIter<T>(T);

macro_rules! tuple_query {
    ($($Q:ident $i:tt),*) => {
        impl<$($Q: Query),*> Query for ($($Q,)*) {
            type Item<'q> = ($($Q::Item<'q>,)*);
            type Guard<'w> = ($($Q::Guard<'w>,)*);
            type Iter<'q> = TupleIter<($($Q::Iter<'q>,)*)>;

            fn matches(archetype: &Archetype) -> bool {
                $($Q::matches(archetype))&&*
            }

            #[track_caller]
            fn borrow(archetype: &Archetype) -> Self::Guard<'_> {
                ($($Q::borrow(archetype),)*)
            }

            fn iter<'q>(guard: &'q mut Self::Guard<'_>) -> Self::Iter<'q> {
                TupleIter(($($Q::iter(&mut guard.$i),)*))
            }

            fn get<'q>(guard: &'q mut Self::Guard<'_>, row: usize) -> Self::Item<'q> {
                ($($Q::get(&mut guard.$i, row),)*)
            }
        }

        impl<$($Q: Iterator),*> Iterator for TupleIter<($($Q,)*)> {
            type Item = ($($Q::Item,)*);

            #[inline]
            fn next(&mut self) -> Option<Self::Item> {
                Some(($(self.0.$i.next()?,)*))
            }
        }

        impl<$($Q: Filter),*> Filter for ($($Q,)*) {
            fn matches(archetype: &Archetype) -> bool {
                $($Q::matches(archetype))&&*
            }
        }
    };
}

tuple_query!(A 0);
tuple_query!(A 0, B 1);
tuple_query!(A 0, B 1, C 2);
tuple_query!(A 0, B 1, C 2, D 3);
tuple_query!(A 0, B 1, C 2, D 3, E 4);
tuple_query!(A 0, B 1, C 2, D 3, E 4, F 5);
tuple_query!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
tuple_query!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

/// Restricts a query without fetching anything: [`With`], [`Without`], or a
/// tuple of filters that must all match.
pub trait Filter {
    #[doc(hidden)]
    fn matches(archetype: &Archetype) -> bool;
}

/// Matches entities that have a component.
pub struct With<T>(PhantomData<T>);

impl<T: Component> Filter for With<T> {
    fn matches(archetype: &Archetype) -> bool {
        archetype.has::<T>()
    }
}

/// Matches entities that lack a component.
pub struct Without<T>(PhantomData<T>);

impl<T: Component> Filter for Without<T> {
    fn matches(archetype: &Archetype) -> bool {
        !archetype.has::<T>()
    }
}

impl Filter for () {
    fn matches(_: &Archetype) -> bool {
        true
    }
}

/// The result of [`World::query`](crate::World::query). Its components stay
/// borrowed until this is dropped.
pub struct QueryBorrow<'w, Q: Query> {
    entities: &'w Entities,
    /// Borrowed archetypes with their indices, in ascending order.
    guards: Vec<(usize, Q::Guard<'w>)>,
}

impl<'w, Q: Query> QueryBorrow<'w, Q> {
    #[track_caller]
    pub(crate) fn new<F: Filter>(entities: &'w Entities, archetypes: &'w [Archetype]) -> Self {
        let mut guards = Vec::new();
        for (index, archetype) in archetypes.iter().enumerate() {
            // Skipping empty archetypes avoids pointless borrow conflicts.
            if !archetype.entities.is_empty() && Q::matches(archetype) && F::matches(archetype) {
                guards.push((index, Q::borrow(archetype)));
            }
        }
        Self { entities, guards }
    }

    /// Visits every matching entity, in no particular order.
    pub fn iter(&mut self) -> QueryIter<'_, 'w, Q> {
        QueryIter {
            guards: self.guards.iter_mut(),
            current: None,
        }
    }

    /// Fetches a single entity, or returns `None` if the query does not match it.
    pub fn get(&mut self, entity: Entity) -> Option<Q::Item<'_>> {
        let location = self.entities.get(entity)?;
        let i = self
            .guards
            .binary_search_by_key(&location.archetype, |(index, _)| *index)
            .ok()?;
        Some(Q::get(&mut self.guards[i].1, location.row))
    }
}

/// Iterates over the results of a query. See [`QueryBorrow::iter`].
pub struct QueryIter<'q, 'w, Q: Query> {
    guards: slice::IterMut<'q, (usize, Q::Guard<'w>)>,
    current: Option<Q::Iter<'q>>,
}

impl<'q, Q: Query> Iterator for QueryIter<'q, '_, Q> {
    type Item = Q::Item<'q>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.current.as_mut().and_then(Iterator::next) {
                return Some(item);
            }
            let (_, guard) = self.guards.next()?;
            self.current = Some(Q::iter(guard));
        }
    }
}
