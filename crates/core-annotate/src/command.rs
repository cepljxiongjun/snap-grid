use crate::{AnnotationId, AnnotationItem};

/// High-level edit commands applied to an [`AnnotationStack`].
#[derive(Debug, Clone, PartialEq)]
pub enum AnnotationCommand {
    /// Appends a new annotation item.
    Add(AnnotationItem),
    /// Removes an annotation item by its id.
    Remove(AnnotationId),
    /// Translates an existing annotation item by `(dx, dy)`.
    Move { id: AnnotationId, dx: f32, dy: f32 },
    /// Replaces an existing annotation item with an updated version.
    Update(AnnotationItem),
    /// Clears all active annotation items.
    Clear,
}

/// Internal reversible record captured at execution time for deterministic undo/redo.
#[derive(Debug, Clone)]
enum HistoryEntry {
    Added {
        item: AnnotationItem,
    },
    Removed {
        index: usize,
        item: AnnotationItem,
    },
    Moved {
        id: AnnotationId,
        dx: f32,
        dy: f32,
    },
    Updated {
        previous: AnnotationItem,
        next: AnnotationItem,
    },
    Cleared {
        previous_items: Vec<AnnotationItem>,
    },
}

/// Command-driven annotation document with bounded or unbounded undo/redo stacks.
#[derive(Debug, Default, Clone)]
pub struct AnnotationStack {
    items: Vec<AnnotationItem>,
    undo_stack: Vec<HistoryEntry>,
    redo_stack: Vec<HistoryEntry>,
    next_id: AnnotationId,
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            next_id: 1,
        }
    }

    /// Allocates a monotonically increasing [`AnnotationId`].
    pub fn allocate_id(&mut self) -> AnnotationId {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Returns all active annotations in bottom-to-top draw order.
    pub fn items(&self) -> &[AnnotationItem] {
        &self.items
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// Executes an [`AnnotationCommand`] and records it on the undo stack.
    ///
    /// Returns `true` if the document state changed.
    pub fn execute(&mut self, command: AnnotationCommand) -> bool {
        let entry = match command {
            AnnotationCommand::Add(item) => {
                if item.id >= self.next_id {
                    self.next_id = item.id.saturating_add(1);
                }
                self.items.push(item.clone());
                Some(HistoryEntry::Added { item })
            }
            AnnotationCommand::Remove(id) => {
                if let Some(index) = self.items.iter().position(|item| item.id == id) {
                    let removed = self.items.remove(index);
                    Some(HistoryEntry::Removed {
                        index,
                        item: removed,
                    })
                } else {
                    None
                }
            }
            AnnotationCommand::Move { id, dx, dy } => {
                if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
                    item.kind.translate(dx, dy);
                    Some(HistoryEntry::Moved { id, dx, dy })
                } else {
                    None
                }
            }
            AnnotationCommand::Update(next) => {
                if let Some(slot) = self.items.iter_mut().find(|item| item.id == next.id) {
                    let previous = std::mem::replace(slot, next.clone());
                    Some(HistoryEntry::Updated { previous, next })
                } else {
                    None
                }
            }
            AnnotationCommand::Clear => {
                if self.items.is_empty() {
                    None
                } else {
                    let previous_items = std::mem::take(&mut self.items);
                    Some(HistoryEntry::Cleared { previous_items })
                }
            }
        };

        if let Some(entry) = entry {
            self.undo_stack.push(entry);
            self.redo_stack.clear();
            true
        } else {
            false
        }
    }

    /// Undoes the most recent command, moving it onto the redo stack.
    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.undo_stack.pop() else {
            return false;
        };

        match &entry {
            HistoryEntry::Added { item } => {
                if let Some(pos) = self.items.iter().rposition(|i| i.id == item.id) {
                    self.items.remove(pos);
                }
            }
            HistoryEntry::Removed { index, item } => {
                let insert_at = (*index).min(self.items.len());
                self.items.insert(insert_at, item.clone());
            }
            HistoryEntry::Moved { id, dx, dy } => {
                if let Some(item) = self.items.iter_mut().find(|i| i.id == *id) {
                    item.kind.translate(-dx, -dy);
                }
            }
            HistoryEntry::Updated { previous, .. } => {
                if let Some(slot) = self.items.iter_mut().find(|i| i.id == previous.id) {
                    *slot = previous.clone();
                }
            }
            HistoryEntry::Cleared { previous_items } => {
                self.items = previous_items.clone();
            }
        }

        self.redo_stack.push(entry);
        true
    }

    /// Re-applies the most recently undone command.
    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.redo_stack.pop() else {
            return false;
        };

        match &entry {
            HistoryEntry::Added { item } => {
                self.items.push(item.clone());
            }
            HistoryEntry::Removed { index, .. } => {
                if *index < self.items.len() {
                    self.items.remove(*index);
                }
            }
            HistoryEntry::Moved { id, dx, dy } => {
                if let Some(item) = self.items.iter_mut().find(|i| i.id == *id) {
                    item.kind.translate(*dx, *dy);
                }
            }
            HistoryEntry::Updated { next, .. } => {
                if let Some(slot) = self.items.iter_mut().find(|i| i.id == next.id) {
                    *slot = next.clone();
                }
            }
            HistoryEntry::Cleared { .. } => {
                self.items.clear();
            }
        }

        self.undo_stack.push(entry);
        true
    }
}

#[cfg(test)]
mod tests {
    use core_models::RectI32;

    use super::*;
    use crate::{AnnotationKind, StrokeStyle};

    #[test]
    fn undo_redo_round_trip() {
        let mut stack = AnnotationStack::new();
        let id = stack.allocate_id();
        let item = AnnotationItem::new(
            id,
            AnnotationKind::Rectangle {
                bounds: RectI32::new(10, 20, 100, 50),
                stroke: StrokeStyle::default(),
            },
        );

        assert!(stack.execute(AnnotationCommand::Add(item)));
        assert_eq!(stack.items().len(), 1);

        assert!(stack.execute(AnnotationCommand::Move {
            id,
            dx: 15.0,
            dy: -5.0,
        }));
        match &stack.items()[0].kind {
            AnnotationKind::Rectangle { bounds, .. } => {
                assert_eq!((bounds.x, bounds.y), (25, 15));
            }
            _ => panic!("expected rectangle"),
        }

        assert!(stack.undo());
        match &stack.items()[0].kind {
            AnnotationKind::Rectangle { bounds, .. } => {
                assert_eq!((bounds.x, bounds.y), (10, 20));
            }
            _ => panic!("expected rectangle"),
        }

        assert!(stack.undo());
        assert!(stack.items().is_empty());

        assert!(stack.redo());
        assert_eq!(stack.items().len(), 1);
    }
}
