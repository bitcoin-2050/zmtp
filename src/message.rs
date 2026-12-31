// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! A message, left where it was received or kept while its reader goes on.

use std::fmt;
use std::ops::Range;

/// The parts that an [`OwnedMessage`] places without memory of its own for them: a node sends three.
const USUAL_PART_COUNT: usize = 4;

/// A message left where it was received: its parts are borrowed from the reader, until it is asked for the next one.
#[derive(Clone, Copy)]
pub struct Message<'reader> {
    /// The parts stand in the bytes kept followed by those received. None of them is cut between the two.
    kept: &'reader [u8],
    received: &'reader [u8],
    parts: &'reader [Range<usize>],
}

impl<'reader> Message<'reader> {
    pub(crate) const fn new(
        kept: &'reader [u8],
        received: &'reader [u8],
        parts: &'reader [Range<usize>],
    ) -> Message<'reader> {
        Message {
            kept,
            received,
            parts,
        }
    }

    /// How many parts it has: one at least.
    #[must_use]
    pub const fn part_count(&self) -> usize {
        self.parts.len()
    }

    /// The part at `index`, from 0; `None` past the last one.
    #[must_use]
    pub fn part(&self, index: usize) -> Option<&'reader [u8]> {
        self.parts.get(index).map(|part| self.body(part))
    }

    /// Its parts, in order.
    pub fn parts(&self) -> impl ExactSizeIterator<Item = &'reader [u8]> + use<'reader> {
        let message = *self;
        self.parts.iter().map(move |part| message.body(part))
    }

    /// Its parts, when there are exactly `COUNT` of them: `let Some([topic, body]) = message.as_array()`.
    #[must_use]
    pub fn as_array<const COUNT: usize>(&self) -> Option<[&'reader [u8]; COUNT]> {
        if self.part_count() != COUNT {
            return None;
        }
        let mut parts = self.parts();
        Some(std::array::from_fn(|_| parts.next().unwrap_or_default()))
    }

    /// A copy of its parts, to keep them while the reader goes on.
    #[must_use]
    pub fn to_vec(&self) -> Vec<Vec<u8>> {
        self.parts().map(<[u8]>::to_vec).collect()
    }

    /// A copy of its parts in one piece of memory, to keep them while the reader goes on: faster to make than
    /// [`Message::to_vec`].
    #[must_use]
    pub fn to_owned_message(&self) -> OwnedMessage {
        let mut bytes = Vec::with_capacity(self.parts().map(<[u8]>::len).sum());
        let mut places = PartPlaces::default();
        for part in self.parts() {
            let start = bytes.len();
            bytes.extend_from_slice(part);
            places.push(start..bytes.len());
        }
        OwnedMessage { bytes, places }
    }

    fn body(&self, part: &Range<usize>) -> &'reader [u8] {
        let kept_bytes = self.kept.len();
        let body = match part.start.checked_sub(kept_bytes) {
            Some(start) => self.received.get(start..part.end - kept_bytes),
            None => self.kept.get(part.clone()),
        };
        body.unwrap_or_default()
    }
}

impl fmt::Debug for Message<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.parts()).finish()
    }
}

/// Where the parts of a message stand in its bytes.
#[derive(Clone, Default)]
struct PartPlaces {
    /// Those of a usual message.
    usual: [Range<usize>; USUAL_PART_COUNT],
    /// All of them, when there are more.
    many: Vec<Range<usize>>,
    count: usize,
}

impl PartPlaces {
    fn push(&mut self, place: Range<usize>) {
        if let Some(free) = self.usual.get_mut(self.count) {
            *free = place;
        } else {
            if self.many.is_empty() {
                self.many.extend_from_slice(&self.usual);
            }
            self.many.push(place);
        }
        self.count += 1;
    }

    fn as_slice(&self) -> &[Range<usize>] {
        self.usual.get(..self.count).unwrap_or(&self.many)
    }
}

/// A message to keep while its reader goes on, or to give to another thread: [`Message`] with its own bytes.
#[derive(Clone)]
pub struct OwnedMessage {
    bytes: Vec<u8>,
    places: PartPlaces,
}

impl OwnedMessage {
    /// The message whose parts stand at these `places` of `bytes`.
    pub(crate) fn new(bytes: Vec<u8>, places: impl Iterator<Item = Range<usize>>) -> OwnedMessage {
        let mut parts = PartPlaces::default();
        places.for_each(|place| parts.push(place));
        OwnedMessage {
            bytes,
            places: parts,
        }
    }

    /// The same message, borrowed.
    #[must_use]
    pub fn as_message(&self) -> Message<'_> {
        Message::new(&[], &self.bytes, self.places.as_slice())
    }

    /// How many parts it has: one at least.
    #[must_use]
    pub const fn part_count(&self) -> usize {
        self.places.count
    }

    /// The part at `index`, from 0; `None` past the last one.
    #[must_use]
    pub fn part(&self, index: usize) -> Option<&[u8]> {
        self.as_message().part(index)
    }

    /// Its parts, in order.
    pub fn parts(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.as_message().parts()
    }

    /// Its parts, when there are exactly `COUNT` of them: `let Some([topic, body]) = message.as_array()`.
    #[must_use]
    pub fn as_array<const COUNT: usize>(&self) -> Option<[&[u8]; COUNT]> {
        self.as_message().as_array()
    }
}

/// Two messages are the same when their parts are, wherever they stand.
impl PartialEq for OwnedMessage {
    fn eq(&self, other: &OwnedMessage) -> bool {
        self.parts().eq(other.parts())
    }
}

impl Eq for OwnedMessage {}

impl fmt::Debug for OwnedMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_message().fmt(formatter)
    }
}
