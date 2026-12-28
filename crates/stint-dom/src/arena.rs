//! A generational arena: the storage underneath every [`crate::Document`].
//!
//! Handles are `(index, generation)` pairs, so a handle to a removed slot can
//! never be mistaken for the node that later reuses the slot.

use std::fmt;

/// Link value meaning "no node".
pub const NULL: u32 = u32::MAX;

/// A generational handle to one slot in an [`Arena`].
///
/// The type is `Copy`, so handles are passed around by value and stored
/// directly inside JS wrapper objects.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeKey {
    pub index: u32,
    pub generation: u32,
}

impl NodeKey {
    /// A key that compares equal to nothing: slot [`NULL`].
    pub const NONE: NodeKey = NodeKey {
        index: NULL,
        generation: 0,
    };
}

impl fmt::Debug for NodeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}.{}", self.index, self.generation)
    }
}

struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// Slot storage with O(1) insert, lookup, remove and slot reuse.
///
/// It is not thread-safe on purpose: a document lives on one thread, so the
/// allocator path carries no atomics.
pub struct Arena<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    live: usize,
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Arena<T> {
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            live: 0,
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: Vec::with_capacity(capacity),
            free: Vec::new(),
            live: 0,
        }
    }

    /// Number of live values.
    #[inline]
    pub fn len(&self) -> usize {
        self.live
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Total slots ever allocated, live or free.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub fn insert(&mut self, value: T) -> NodeKey {
        let key = match self.free.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.value = Some(value);
                NodeKey {
                    index,
                    generation: slot.generation,
                }
            }
            None => {
                let index = self.slots.len() as u32;
                debug_assert!(index < NULL, "arena exhausted");
                self.slots.push(Slot {
                    generation: 1,
                    value: Some(value),
                });
                NodeKey {
                    index,
                    generation: 1,
                }
            }
        };
        self.live += 1;
        key
    }

    #[inline]
    pub fn get(&self, key: NodeKey) -> Option<&T> {
        self.slots
            .get(key.index as usize)
            .filter(|slot| slot.generation == key.generation)
            .and_then(|slot| slot.value.as_ref())
    }

    #[inline]
    pub fn get_mut(&mut self, key: NodeKey) -> Option<&mut T> {
        self.slots
            .get_mut(key.index as usize)
            .filter(|slot| slot.generation == key.generation)
            .and_then(|slot| slot.value.as_mut())
    }

    #[inline]
    pub fn contains(&self, key: NodeKey) -> bool {
        self.get(key).is_some()
    }

    pub fn remove(&mut self, key: NodeKey) -> Option<T> {
        let slot = self.slots.get_mut(key.index as usize)?;
        if slot.generation != key.generation {
            return None;
        }
        let value = slot.value.take()?;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free.push(key.index);
        self.live -= 1;
        Some(value)
    }

    /// Live values with their keys, in slot order.
    pub fn iter(&self) -> impl Iterator<Item = (NodeKey, &T)> {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            slot.value.as_ref().map(|value| {
                (
                    NodeKey {
                        index: index as u32,
                        generation: slot.generation,
                    },
                    value,
                )
            })
        })
    }

    /// The key currently stored at `index`, if the slot is live.
    #[inline]
    pub fn key_at(&self, index: u32) -> Option<NodeKey> {
        if index == NULL {
            return None;
        }
        let slot = self.slots.get(index as usize)?;
        if slot.value.is_some() {
            Some(NodeKey {
                index,
                generation: slot.generation,
            })
        } else {
            None
        }
    }

    /// Live value at `index`, without a generation check.
    ///
    /// Only for indices that are known to be live right now, such as the
    /// links between nodes of a document.
    #[inline]
    pub fn get_at(&self, index: u32) -> Option<&T> {
        self.slots
            .get(index as usize)
            .and_then(|slot| slot.value.as_ref())
    }

    /// Mutable [`Arena::get_at`].
    #[inline]
    pub fn get_mut_at(&mut self, index: u32) -> Option<&mut T> {
        self.slots
            .get_mut(index as usize)
            .and_then(|slot| slot.value.as_mut())
    }

    /// Remove the value at `index`, without a generation check.
    pub fn remove_at(&mut self, index: u32) -> Option<T> {
        if index == NULL {
            return None;
        }
        let slot = self.slots.get_mut(index as usize)?;
        let value = slot.value.take()?;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free.push(index);
        self.live -= 1;
        Some(value)
    }

    /// Stable address of a slot, for as long as the arena does not grow.
    ///
    /// Used to give the selector engine an identity for a node that stays
    /// constant for the duration of one matching operation.
    #[inline]
    pub fn slot_address(&self, index: u32) -> *const u8 {
        self.slots
            .get(index as usize)
            .map_or(std::ptr::null(), |slot| slot as *const Slot<T> as *const u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_keys_never_resolve() {
        let mut arena = Arena::new();
        let a = arena.insert(10u32);
        assert_eq!(arena.remove(a), Some(10));
        assert_eq!(arena.get(a), None);
        let b = arena.insert(20u32);
        assert_eq!(a.index, b.index, "the slot is reused");
        assert_ne!(a, b, "but the generation differs");
        assert_eq!(arena.get(a), None);
        assert_eq!(arena.get(b), Some(&20));
        assert_eq!(arena.len(), 1);
    }

    #[test]
    fn iterate_skips_holes() {
        let mut arena = Arena::new();
        let a = arena.insert('a');
        let b = arena.insert('b');
        let c = arena.insert('c');
        arena.remove(b);
        let got: Vec<_> = arena
            .iter()
            .map(|(key, value)| (key == a || key == c, *value))
            .collect();
        assert_eq!(got, vec![(true, 'a'), (true, 'c')]);
    }
}
