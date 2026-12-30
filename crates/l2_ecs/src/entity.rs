use std::fmt;

/// Identifies an entity. Ids of despawned entities are never valid again, even
/// though their index is reused.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    /// A number that no other entity of the same world has, not even later.
    pub fn to_bits(self) -> u64 {
        u64::from(self.generation) << 32 | u64::from(self.index)
    }
}

impl fmt::Debug for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}v{}", self.index, self.generation)
    }
}

/// The entity has been despawned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoSuchEntity(pub Entity);

impl fmt::Display for NoSuchEntity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "entity {:?} does not exist", self.0)
    }
}

impl std::error::Error for NoSuchEntity {}

/// Where an entity's components are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Location {
    pub archetype: usize,
    pub row: usize,
}

#[derive(Debug)]
struct Slot {
    generation: u32,
    location: Option<Location>,
}

/// Hands out entity ids and tracks where each living entity is stored.
#[derive(Debug, Default)]
pub(crate) struct Entities {
    slots: Vec<Slot>,
    free: Vec<u32>,
}

impl Entities {
    /// Creates an entity stored at `location`.
    pub fn insert(&mut self, location: Location) -> Entity {
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.location = Some(location);
            return Entity {
                index,
                generation: slot.generation,
            };
        }
        let index = u32::try_from(self.slots.len()).expect("too many entities");
        self.slots.push(Slot {
            generation: 0,
            location: Some(location),
        });
        Entity {
            index,
            generation: 0,
        }
    }

    pub fn remove(&mut self, entity: Entity) -> Option<Location> {
        let location = self.get(entity)?;
        let slot = &mut self.slots[entity.index as usize];
        slot.location = None;
        // Retire a slot whose generations are used up instead of repeating ids.
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(entity.index);
        }
        Some(location)
    }

    pub fn get(&self, entity: Entity) -> Option<Location> {
        self.slots
            .get(entity.index as usize)
            .filter(|slot| slot.generation == entity.generation)?
            .location
    }

    /// Updates the location of a living entity.
    pub fn set(&mut self, entity: Entity, location: Location) {
        self.slots[entity.index as usize].location = Some(location);
    }
}
