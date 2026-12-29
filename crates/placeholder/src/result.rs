//! Port of `lib/Result.js`.
//!
//! The `mask` of the JS is not kept: only `/parser/query` reads it.

use std::collections::BTreeSet;

use crate::queries::Row;

pub(crate) struct Pos {
    pub(crate) subject: isize,
    pub(crate) object: isize,
    pub(crate) prev_object: isize,
}

pub(crate) struct QueryResult {
    pub(crate) group: Vec<String>,
    /// The matched ids. The JS keeps them as the keys of an object, in ascending order.
    pub(crate) ids: BTreeSet<i64>,
    pub(crate) pos: Pos,
    pub(crate) reset: bool,
}

impl QueryResult {
    pub(crate) fn new(group: Vec<String>) -> Self {
        let n = group.len() as isize;
        Self { group, ids: BTreeSet::new(), pos: Pos { subject: n - 2, object: n - 1, prev_object: -1 }, reset: false }
    }

    fn at(&self, i: isize) -> &str {
        &self.group[usize::try_from(i).expect("position in the group")]
    }

    pub(crate) fn subject(&self) -> &str {
        self.at(self.pos.subject)
    }

    pub(crate) fn object(&self) -> &str {
        self.at(self.pos.object)
    }

    pub(crate) fn previous_object(&self) -> &str {
        self.at(self.pos.prev_object)
    }

    /// Intersect the current ids with new rows: keep the subjects whose object is a current id.
    pub(crate) fn intersect(&mut self, rows: &[Row]) {
        if rows.is_empty() {
            self.pos.subject -= 1;
            return;
        }

        // First rows found for the query.
        if self.ids.is_empty() {
            self.ids = rows.iter().map(|r| r.subject_id).collect();
            self.pos.object = self.pos.subject;
            self.pos.subject = self.pos.object - 1;
            return;
        }

        let children: BTreeSet<i64> = rows.iter().filter(|r| r.object_id.is_some_and(|o| self.ids.contains(&o))).map(|r| r.subject_id).collect();
        if !children.is_empty() {
            self.ids = children;
            self.pos.object = self.pos.subject;
            self.pos.subject = self.pos.object - 1;
            return;
        }

        self.pos.subject -= 1;
    }
}
