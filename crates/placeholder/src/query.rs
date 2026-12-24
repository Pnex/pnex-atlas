//! Port of `prototype/query.js`.

use crate::result::QueryResult;
use crate::token_index::TokenIndex;

impl TokenIndex<'_> {
    /// `reduce`: walk the group from right to left and keep the subjects that are children
    /// of the matched objects.
    fn reduce(&self, res: &mut QueryResult) -> rusqlite::Result<()> {
        loop {
            // The last subject of this iteration.
            if res.pos.subject == -1 {
                if res.pos.object > 1 {
                    // Move on to the next object and check the subjects at its left.
                    res.reset = true;
                    res.pos.prev_object = res.pos.object;
                    res.pos.object -= 1;
                    res.pos.subject = res.pos.object - 1;
                } else {
                    // Nothing matched: return the ids of the rightmost token.
                    if res.ids.is_empty() {
                        let last = res.group.last().expect("a group is not empty").clone();
                        let rows = self.match_subject_distinct_subject_ids(&last)?;
                        res.intersect(&rows);
                    }
                    return Ok(());
                }
            }

            if res.reset {
                res.reset = false;
                let rows = self.match_subject_distinct_subject_ids(res.previous_object())?;
                res.intersect(&rows);
            } else {
                let rows = self.match_subject_object(res.subject(), res.object())?;
                // No parent-child row: take the features near the object instead.
                let rows = if rows.is_empty() {
                    self.match_subject_object_geom_intersects(res.subject(), res.object())?
                } else {
                    rows
                };
                res.intersect(&rows);
            }
        }
    }

    fn query_group(&self, group: Vec<String>) -> rusqlite::Result<QueryResult> {
        let mut res = QueryResult::new(group);
        if !res.group.is_empty() {
            self.reduce(&mut res)?;
        }
        Ok(res)
    }

    /// The ids that match `text`: the union of the ids of each group.
    pub(crate) fn query(&self, text: &str) -> rusqlite::Result<QueryResult> {
        let mut groups = self.tokenize(text)?.into_iter();
        let Some(first) = groups.next() else {
            return Ok(QueryResult::new(Vec::new()));
        };
        let mut merged = self.query_group(first)?;
        for group in groups {
            merged.ids.extend(self.query_group(group)?.ids);
        }
        Ok(merged)
    }
}
