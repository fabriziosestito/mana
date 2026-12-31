//! The messages of a process that its home scheduler has taken from the ingress
//! queue. Only the home scheduler touches them.
//!
//! No message that is older than a reference can hold it. So a receive in which
//! every clause needs the same reference can start behind the messages that were
//! there when the process made the reference.

use super::*;

/// Most processes wait for one reference at a time. The newest marks stay.
const MAX_MARKS: usize = 8;

#[derive(Default)]
pub(crate) struct Mailbox {
    messages: VecDeque<u64>,
    /// The place of the message that the current receive looks at.
    cursor: usize,
    /// References of the process, and how many of the messages are older. A
    /// reference without a mark has no older ones, or its mark is lost.
    marks: VecDeque<(u64, usize)>,
}

impl Mailbox {
    pub(crate) fn push(&mut self, message: u64) {
        self.messages.push_back(message);
    }

    pub(crate) fn len(&self) -> usize {
        self.messages.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &u64> {
        self.messages.iter()
    }

    /// The slots of the messages, for the collector.
    pub(crate) fn gc_slots(&mut self) -> impl Iterator<Item = &mut u64> {
        self.messages.iter_mut()
    }

    /// The message that the current receive looks at.
    pub(crate) fn current(&self) -> Option<u64> {
        self.messages.get(self.cursor).copied()
    }

    pub(crate) fn skip_current(&mut self) {
        self.cursor += 1;
    }

    /// The messages that a receive skipped are visible to the next one.
    pub(crate) fn end_receive(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn remove_current(&mut self) {
        self.remove(self.cursor);
    }

    pub(crate) fn remove(&mut self, place: usize) -> Option<u64> {
        let message = self.messages.remove(place)?;
        for (_, older) in &mut self.marks {
            *older -= (place < *older) as usize;
        }
        self.cursor -= (place < self.cursor) as usize;
        Some(message)
    }

    /// Call this when the process makes a reference, before anyone else can know
    /// it. A message in the ingress queue counts as newer.
    pub(crate) fn mark(&mut self, reference: u64) {
        if self.messages.is_empty() {
            return;
        }
        if self.marks.len() == MAX_MARKS {
            self.marks.pop_front();
        }
        self.marks.push_back((reference, self.messages.len()));
    }

    /// How many of the first messages cannot hold the reference.
    fn older_than(&self, reference: u64) -> usize {
        let mark = self.marks.iter().find(|(r, _)| *r == reference);
        mark.map_or(0, |&(_, older)| older)
    }

    /// Starts a receive that only takes a message with the reference.
    pub(crate) fn start_at(&mut self, reference: u64) {
        self.cursor = self.older_than(reference);
    }

    /// Removes the messages for which `gone` holds. Each of them holds
    /// `reference`, if there is one.
    pub(crate) fn remove_all(&mut self, reference: Option<u64>, mut gone: impl FnMut(u64) -> bool) {
        let first = reference.map_or(0, |r| self.older_than(r));
        let places = (first..self.len()).filter(|&i| gone(self.messages[i]));
        for place in places.collect::<Vec<_>>().into_iter().rev() {
            self.remove(place);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small(n: u64) -> u64 {
        n << 3 | TAG_SMALL
    }

    fn mailbox(messages: std::ops::Range<u64>) -> Mailbox {
        let mut mailbox = Mailbox::default();
        messages.for_each(|n| mailbox.push(small(n)));
        mailbox
    }

    #[test]
    fn a_mark_follows_the_messages() {
        let [a, b] = [1u64, 2].map(|id| id << 4 | REF_TAG4);
        let mut mailbox = mailbox(0..5);
        mailbox.mark(a);
        mailbox.push(small(5));
        mailbox.mark(b);
        mailbox.push(small(6));
        let first = |mailbox: &mut Mailbox, reference| {
            mailbox.start_at(reference);
            let message = mailbox.current();
            mailbox.end_receive();
            message
        };
        assert_eq!(first(&mut mailbox, a), Some(small(5)));
        assert_eq!(first(&mut mailbox, b), Some(small(6)));
        assert_eq!(mailbox.remove(2), Some(small(2)));
        assert_eq!(first(&mut mailbox, a), Some(small(5)));
        assert_eq!(first(&mut mailbox, b), Some(small(6)));
        assert_eq!(mailbox.remove(4), Some(small(5)));
        assert_eq!(first(&mut mailbox, a), Some(small(6)));
        assert_eq!(first(&mut mailbox, b), Some(small(6)));
        mailbox.remove_all(None, |m| m != small(6));
        assert_eq!(first(&mut mailbox, a), Some(small(6)));
        assert_eq!(first(&mut mailbox, b), Some(small(6)));
        mailbox.remove_all(Some(a), |_| true);
        assert_eq!(first(&mut mailbox, a), None);
        mailbox.push(small(7));
        assert_eq!(first(&mut mailbox, a), Some(small(7)));
        assert_eq!(first(&mut mailbox, b), Some(small(7)));
    }

    #[test]
    fn a_lost_mark_skips_nothing() {
        let mut mailbox = mailbox(0..3);
        let references: Vec<u64> = (1..20).map(|id| id << 4 | REF_TAG4).collect();
        references.iter().for_each(|&r| mailbox.mark(r));
        mailbox.start_at(references[0]);
        assert_eq!(mailbox.current(), Some(small(0)));
        mailbox.start_at(references[18]);
        assert_eq!(mailbox.current(), None);
        mailbox.start_at(small(1));
        assert_eq!(mailbox.current(), Some(small(0)));
    }
}
