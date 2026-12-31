use std::collections::BTreeMap;

/// Open files or sockets by handle. A handle is never used twice, so a term
/// that outlives a close cannot reach another resource.
pub(crate) struct Handles<T> {
    next: usize,
    live: BTreeMap<usize, T>,
}

impl<T> Handles<T> {
    pub(crate) const fn new() -> Handles<T> {
        Handles {
            next: 0,
            live: BTreeMap::new(),
        }
    }

    pub(crate) fn insert(&mut self, value: T) -> usize {
        let handle = self.next;
        self.next += 1;
        self.live.insert(handle, value);
        handle
    }

    pub(crate) fn contains(&self, handle: usize) -> bool {
        self.live.contains_key(&handle)
    }

    pub(crate) fn get(&self, handle: usize) -> Option<&T> {
        self.live.get(&handle)
    }

    pub(crate) fn get_mut(&mut self, handle: usize) -> Option<&mut T> {
        self.live.get_mut(&handle)
    }

    pub(crate) fn remove(&mut self, handle: usize) -> Option<T> {
        self.live.remove(&handle)
    }

    /// The newest handle's value, of those that `wanted` accepts.
    pub(crate) fn last_where(&mut self, wanted: impl Fn(&T) -> bool) -> Option<&mut T> {
        self.live.values_mut().rev().find(|value| wanted(value))
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = (usize, &mut T)> {
        self.live.iter_mut().map(|(&handle, value)| (handle, value))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.live.iter().map(|(&handle, value)| (handle, value))
    }
}
