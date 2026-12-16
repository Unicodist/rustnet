//! A FIFO/LIFO list of waiters with O(1) insertion and removal by key.
//!
//! The list lives in a slab (`Vec`) and links entries by index, so removing a
//! waiter whose future was dropped is O(1) and needs no `unsafe`. Keys carry a
//! generation, so a key whose slot was freed and reused is recognized as stale.

const NIL: u32 = u32::MAX;

/// Identifies an entry in a [`WaiterList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key {
    index: u32,
    generation: u32,
}

#[derive(Debug)]
struct Slot<T> {
    value: Option<T>,
    generation: u32,
    prev: u32,
    next: u32,
}

#[derive(Debug)]
pub(crate) struct WaiterList<T> {
    slots: Vec<Slot<T>>,
    head: u32,
    tail: u32,
    free: u32,
    len: usize,
}

impl<T> Default for WaiterList<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> WaiterList<T> {
    pub(crate) const fn new() -> Self {
        Self { slots: Vec::new(), head: NIL, tail: NIL, free: NIL, len: 0 }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends `value` at the back and returns its key.
    pub(crate) fn push_back(&mut self, value: T) -> Key {
        let index = if self.free != NIL {
            let index = self.free;
            let slot = &mut self.slots[index as usize];
            self.free = slot.next;
            slot.value = Some(value);
            slot.prev = self.tail;
            slot.next = NIL;
            index
        } else {
            let index = u32::try_from(self.slots.len()).ok().filter(|&i| i != NIL).expect("too many waiters");
            self.slots.push(Slot { value: Some(value), generation: 0, prev: self.tail, next: NIL });
            index
        };
        if self.tail != NIL {
            self.slots[self.tail as usize].next = index;
        } else {
            self.head = index;
        }
        self.tail = index;
        self.len += 1;
        Key { index, generation: self.slots[index as usize].generation }
    }

    fn slot_of(&self, key: Key) -> Option<&Slot<T>> {
        self.slots.get(key.index as usize).filter(|s| s.generation == key.generation && s.value.is_some())
    }

    /// Whether `key` still names an entry in the list.
    #[cfg(test)]
    pub(crate) fn contains(&self, key: Key) -> bool {
        self.slot_of(key).is_some()
    }

    /// The value for `key`, if it is still in the list.
    pub(crate) fn get_mut(&mut self, key: Key) -> Option<&mut T> {
        self.slots.get_mut(key.index as usize).filter(|s| s.generation == key.generation).and_then(|s| s.value.as_mut())
    }

    /// Removes the entry for `key`, if it is still in the list.
    pub(crate) fn remove(&mut self, key: Key) -> Option<T> {
        self.slot_of(key)?;
        Some(self.unlink(key.index))
    }

    fn unlink(&mut self, index: u32) -> T {
        let (prev, next, value) = {
            let slot = &mut self.slots[index as usize];
            let value = slot.value.take().expect("linked slot holds a value");
            slot.generation = slot.generation.wrapping_add(1);
            (slot.prev, slot.next, value)
        };
        if prev != NIL {
            self.slots[prev as usize].next = next;
        } else {
            self.head = next;
        }
        if next != NIL {
            self.slots[next as usize].prev = prev;
        } else {
            self.tail = prev;
        }
        let slot = &mut self.slots[index as usize];
        slot.next = self.free;
        slot.prev = NIL;
        self.free = index;
        self.len -= 1;
        value
    }

    /// Removes and returns the oldest entry.
    pub(crate) fn pop_front(&mut self) -> Option<T> {
        (self.head != NIL).then(|| self.unlink(self.head))
    }

    /// Removes and returns the oldest entry if `take` accepts it.
    pub(crate) fn pop_front_if(&mut self, take: impl FnOnce(&T) -> bool) -> Option<T> {
        let head = self.slots.get(self.head as usize)?.value.as_ref()?;
        if take(head) { self.pop_front() } else { None }
    }

    /// Removes and returns the newest entry together with the key it had.
    pub(crate) fn pop_back_with_key(&mut self) -> Option<(Key, T)> {
        if self.tail == NIL {
            return None;
        }
        let index = self.tail;
        let key = Key { index, generation: self.slots[index as usize].generation };
        Some((key, self.unlink(index)))
    }

    /// Removes every entry for which `keep` returns `false`.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&mut T) -> bool) {
        let mut index = self.head;
        while index != NIL {
            let next = self.slots[index as usize].next;
            let value = self.slots[index as usize].value.as_mut().expect("linked slot holds a value");
            if !keep(value) {
                drop(self.unlink(index));
            }
            index = next;
        }
    }
}

/// Wakers collected under a lock and woken after it is released, so a waker
/// that does real work (or polls synchronously) cannot deadlock on the lock.
/// Holds one inline and spills to the heap beyond that.
pub(crate) struct WakeList {
    // Usually zero or one waker: keep the first inline, spill the rest.
    first: Option<std::task::Waker>,
    rest: Vec<std::task::Waker>,
}

impl WakeList {
    pub(crate) const fn new() -> Self {
        Self { first: None, rest: Vec::new() }
    }

    pub(crate) fn push(&mut self, waker: std::task::Waker) {
        if self.first.is_none() {
            self.first = Some(waker);
        } else {
            self.rest.push(waker);
        }
    }

    pub(crate) fn wake_all(&mut self) {
        if let Some(waker) = self.first.take() {
            waker.wake();
        }
        self.rest.drain(..).for_each(std::task::Waker::wake);
    }
}

impl Drop for WakeList {
    fn drop(&mut self) {
        self.wake_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_lifo_and_removal() {
        let mut list = WaiterList::default();
        let a = list.push_back('a');
        let b = list.push_back('b');
        let c = list.push_back('c');
        assert_eq!(list.len(), 3);
        assert_eq!(list.remove(b), Some('b'));
        assert_eq!(list.remove(b), None);
        assert!(!list.contains(b));
        let d = list.push_back('d'); // reuses b's slot with a new generation
        assert_ne!(b, d);
        assert!(!list.contains(b));
        assert_eq!(list.pop_front(), Some('a'));
        assert!(!list.contains(a));
        assert_eq!(list.pop_back_with_key().map(|(k, v)| (k == d, v)), Some((true, 'd')));
        assert_eq!(list.get_mut(c), Some(&mut 'c'));
        list.retain(|v| *v != 'c');
        assert!(list.is_empty());
        assert_eq!(list.pop_front(), None);
        assert_eq!(list.pop_back_with_key(), None);
    }

    #[test]
    fn order_is_preserved_across_reuse() {
        let mut list = WaiterList::default();
        let keys: Vec<_> = (0..10).map(|i| list.push_back(i)).collect();
        for k in keys.iter().step_by(2) {
            list.remove(*k);
        }
        for i in 10..15 {
            list.push_back(i);
        }
        let mut out = Vec::new();
        while let Some(v) = list.pop_front() {
            out.push(v);
        }
        assert_eq!(out, [1, 3, 5, 7, 9, 10, 11, 12, 13, 14]);
    }
}
