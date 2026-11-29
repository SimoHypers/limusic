//! The play queue. No dependencies, so `rustc --edition 2021 --test src/queue.rs` tests it alone.

#[derive(Debug)]
pub struct Queue<T> {
    items: Vec<T>,
    current: Option<usize>,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self { items: Vec::new(), current: None }
    }
}

impl<T: Clone> Queue<T> {
    pub fn items(&self) -> &[T] {
        &self.items
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&T> {
        self.items.get(self.current?)
    }

    /// Replace the queue and select `index`. False (and no change) if it is out of range.
    pub fn replace(&mut self, items: &[T], index: usize) -> bool {
        if index >= items.len() {
            return false;
        }
        self.items = items.to_vec();
        self.current = Some(index);
        true
    }

    pub fn push(&mut self, item: T) {
        self.items.push(item);
    }

    pub fn jump(&mut self, index: usize) -> bool {
        let ok = index < self.items.len();
        if ok {
            self.current = Some(index);
        }
        ok
    }

    pub fn next(&mut self) -> bool {
        let to = self.current.map_or(0, |i| i + 1);
        self.jump(to)
    }

    pub fn prev(&mut self) -> bool {
        match self.current {
            Some(i) if i > 0 => self.jump(i - 1),
            _ => false,
        }
    }

    /// Remove an entry. True if it was the selected one: the selection then moves to the entry
    /// that took its place, or to nothing if it was the last.
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.items.len() {
            return false;
        }
        self.items.remove(index);
        match self.current {
            Some(c) if index < c => {
                self.current = Some(c - 1);
                false
            }
            Some(c) if index == c => {
                self.current = (c < self.items.len()).then_some(c);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue() -> Queue<char> {
        let mut q = Queue::default();
        assert!(q.replace(&['a', 'b', 'c'], 1));
        q
    }

    #[test]
    fn moves_stop_at_both_ends() {
        let mut q = queue();
        assert!(q.next());
        assert!(!q.next());
        assert_eq!(q.current(), Some(&'c'));
        assert!(q.prev() && q.prev());
        assert!(!q.prev());
        assert_eq!(q.current(), Some(&'a'));
    }

    #[test]
    fn removing_keeps_the_selection_on_the_same_song() {
        let mut q = queue();
        assert!(!q.remove(0));
        assert_eq!(q.current(), Some(&'b'));
        assert!(!q.remove(1));
        assert_eq!(q.current(), Some(&'b'));
    }

    #[test]
    fn removing_the_selection_moves_to_its_successor() {
        let mut q = queue();
        assert!(q.remove(1));
        assert_eq!(q.current(), Some(&'c'));
        assert!(q.remove(1));
        assert_eq!(q.current(), None);
    }

    #[test]
    fn bad_indexes_change_nothing() {
        let mut q = queue();
        assert!(!q.replace(&['z'], 1));
        assert!(!q.jump(9));
        assert!(!q.remove(9));
        assert_eq!(q.current(), Some(&'b'));
        assert_eq!(q.items().len(), 3);
    }

    #[test]
    fn a_pushed_song_waits_to_be_selected() {
        let mut q = Queue::default();
        q.push('a');
        assert_eq!(q.current(), None);
        assert!(q.next());
        assert_eq!(q.current(), Some(&'a'));
    }
}
