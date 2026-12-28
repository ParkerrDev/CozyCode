//! Writing spans to the database: when they end, and while they are open.
//!
//! A span that is still open has a row whose end is moved forward every half
//! minute. If the daemon is killed, or the power goes, the row is the span as
//! it stood a moment ago; nothing has to be recovered. A reader sees the open
//! span as well, up to half a minute behind.

use crate::span::Span;
use crate::store::{RowId, Store, StoreError};
use crate::time::{Calendar, Millis, SECOND};
use crate::tracker::{Closed, Live, SpanId};

/// How often an open span's row is brought up to date.
pub const CHECKPOINT_EVERY: Millis = 30 * SECOND;

/// The database as the daemon writes to it.
#[derive(Debug)]
pub struct Recorder {
    store: Store,
    calendar: Calendar,
    min_span: Millis,
    /// The row written for the span that is open, if one has been.
    row: Option<(SpanId, RowId)>,
    last_checkpoint: Millis,
}

impl Recorder {
    /// A recorder that writes to `store`, and dates spans on `calendar`. A
    /// span shorter than `min_span` is never written.
    #[must_use]
    pub fn new(store: Store, calendar: Calendar, min_span: Millis) -> Self {
        Self {
            store,
            calendar,
            min_span,
            row: None,
            last_checkpoint: Millis::MIN,
        }
    }

    /// The database, for the questions that are not about writing.
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The calendar spans are dated on.
    #[must_use]
    pub fn calendar(&self) -> &Calendar {
        &self.calendar
    }

    /// A span ended. Write it, or take back the row written for it part way
    /// through if it turned out not to be worth keeping.
    ///
    /// # Errors
    ///
    /// When the database refuses the write.
    pub fn closed(&mut self, closed: &Closed) -> Result<(), StoreError> {
        let row = match self.row {
            Some((id, row)) if id == closed.id => self.row.take().map(|_| row),
            _ => None,
        };
        match (closed.keep, row) {
            (true, Some(row)) => self.store.set_end(row, closed.span.end),
            (true, None) => self.insert(&closed.span).map(drop),
            (false, Some(row)) => self.store.delete(row),
            (false, None) => Ok(()),
        }
    }

    /// Bring the row of the span that is open up to date, if it is time to.
    ///
    /// # Errors
    ///
    /// When the database refuses the write.
    pub fn checkpoint(&mut self, live: &Live, now: Millis) -> Result<(), StoreError> {
        if now.saturating_sub(self.last_checkpoint) < CHECKPOINT_EVERY {
            return Ok(());
        }
        if live.span.millis() < self.min_span {
            return Ok(());
        }
        self.last_checkpoint = now;
        match self.row {
            Some((id, row)) if id == live.id => self.store.set_end(row, live.span.end),
            _ => {
                let row = self.insert(&live.span)?;
                self.row = Some((live.id, row));
                Ok(())
            }
        }
    }

    fn insert(&self, span: &Span) -> Result<RowId, StoreError> {
        self.store.insert(span, self.calendar.day_of(span.start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Reader;
    use crate::time::Day;

    fn setup() -> (tempfile::TempDir, Recorder, Reader) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("steward.db");
        let recorder = Recorder::new(Store::open(&path).unwrap(), Calendar::fixed(0), SECOND);
        let reader = Reader::open(&path).unwrap();
        (dir, recorder, reader)
    }

    fn live(id: u64, start: Millis, end: Millis) -> Live {
        Live {
            id: SpanId(id),
            span: Span {
                app: "kitty".into(),
                title: None,
                start,
                end,
            },
        }
    }

    fn closed(id: u64, start: Millis, end: Millis, keep: bool) -> Closed {
        Closed {
            id: SpanId(id),
            span: live(id, start, end).span,
            keep,
        }
    }

    fn kitty_seconds(reader: &Reader) -> i64 {
        let day = Day::parse("1970-01-01").unwrap();
        reader
            .totals_by_app(day, day)
            .unwrap()
            .first()
            .map_or(0, |total| total.millis / SECOND)
    }

    #[test]
    fn a_span_is_written_when_it_ends() {
        let (_dir, mut recorder, reader) = setup();
        recorder.closed(&closed(1, 0, 10 * SECOND, true)).unwrap();
        assert_eq!(kitty_seconds(&reader), 10);
        recorder
            .closed(&closed(2, 20 * SECOND, 25 * SECOND, false))
            .unwrap();
        assert_eq!(kitty_seconds(&reader), 10);
    }

    #[test]
    fn an_open_span_is_written_part_way_and_finished_in_the_same_row() {
        let (_dir, mut recorder, reader) = setup();
        // Too young to be worth a row.
        recorder.checkpoint(&live(1, 0, SECOND / 2), 0).unwrap();
        assert_eq!(kitty_seconds(&reader), 0);
        recorder
            .checkpoint(&live(1, 0, 40 * SECOND), 40 * SECOND)
            .unwrap();
        assert_eq!(kitty_seconds(&reader), 40);
        // Not due again yet: the row stays as it was.
        recorder
            .checkpoint(&live(1, 0, 50 * SECOND), 50 * SECOND)
            .unwrap();
        assert_eq!(kitty_seconds(&reader), 40);
        recorder
            .checkpoint(&live(1, 0, 80 * SECOND), 80 * SECOND)
            .unwrap();
        assert_eq!(kitty_seconds(&reader), 80);
        // The span ends: the one row is finished, not a second one added.
        recorder.closed(&closed(1, 0, 90 * SECOND, true)).unwrap();
        assert_eq!(kitty_seconds(&reader), 90);
    }

    #[test]
    fn a_span_cut_short_after_it_was_written_is_shrunk_or_taken_back() {
        let (_dir, mut recorder, reader) = setup();
        recorder
            .checkpoint(&live(1, 0, 40 * SECOND), 40 * SECOND)
            .unwrap();
        // The person had stopped at 5 s: idle was only reported at 160 s.
        recorder.closed(&closed(1, 0, 5 * SECOND, true)).unwrap();
        assert_eq!(kitty_seconds(&reader), 5);
        recorder
            .checkpoint(&live(2, 200 * SECOND, 260 * SECOND), 260 * SECOND)
            .unwrap();
        recorder
            .closed(&closed(2, 200 * SECOND, 200 * SECOND, false))
            .unwrap();
        assert_eq!(kitty_seconds(&reader), 5);
    }
}
