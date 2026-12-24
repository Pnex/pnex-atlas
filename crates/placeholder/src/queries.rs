//! Port of `lib/Queries.js`, with the SQL files of `query/`.
//!
//! Error rules of the JS: an error of `prepare` (or of `_hasTooManyCombinations`) is thrown
//! and the HTTP route answers 500, so it is returned here. An error of the execution
//! is logged and gives no rows, so it gives no rows here.

use rusqlite::{Params, named_params};

use crate::analysis::PARTIAL_TOKEN_SUFFIX;
use crate::token_index::TokenIndex;

const MAX_RESULTS: i64 = 100;
// shortcut: the JS reads `RTREE_THRESHOLD` from the environment; the Oracle does not set it, add a parameter if one is needed.
const RTREE_THRESHOLD: f64 = 0.2;

const COUNT_TOKENS: &str = include_str!("query/count_tokens.sql");
const HAS_SUBJECT_AUTOCOMPLETE: &str = include_str!("query/has_subject_autocomplete.sql");
const MATCH_SUBJECT_AUTOCOMPLETE_DISTINCT_SUBJECT_IDS: &str =
    include_str!("query/match_subject_autocomplete_distinct_subject_ids.sql");
const MATCH_SUBJECT_DISTINCT_SUBJECT_IDS: &str =
    include_str!("query/match_subject_distinct_subject_ids.sql");
const MATCH_SUBJECT_OBJECT_AUTOCOMPLETE: &str =
    include_str!("query/match_subject_object_autocomplete.sql");
const MATCH_SUBJECT_OBJECT_GEOM_INTERSECTS_AUTOCOMPLETE: &str =
    include_str!("query/match_subject_object_geom_intersects_autocomplete.sql");
const MATCH_SUBJECT_OBJECT_GEOM_INTERSECTS: &str =
    include_str!("query/match_subject_object_geom_intersects.sql");
const MATCH_SUBJECT_OBJECT: &str = include_str!("query/match_subject_object.sql");

/// One row of a match query: `subjectId`, and `objectId` if the query has one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    pub(crate) subject_id: i64,
    pub(crate) object_id: Option<i64>,
}

fn is_partial(token: &str) -> bool {
    token.ends_with(PARTIAL_TOKEN_SUFFIX)
}

/// `.replace(/ /g, '_').replace(REMOVE_PARTIAL_TOKEN_REGEX, '')`.
fn fts_token(token: &str) -> String {
    token.replace(' ', "_").replace(PARTIAL_TOKEN_SUFFIX, "")
}

impl TokenIndex<'_> {
    fn query_bool(&self, sql: &str, args: impl Params) -> rusqlite::Result<bool> {
        let mut stmt = self.db.prepare_cached(sql.trim())?;
        Ok(stmt.exists(args).unwrap_or(false))
    }

    fn query_all(
        &self,
        sql: &str,
        args: impl Params,
        with_object: bool,
    ) -> rusqlite::Result<Vec<Row>> {
        let mut stmt = self.db.prepare_cached(sql.trim())?;
        let rows = stmt.query_map(args, |r| {
            Ok(Row {
                subject_id: r.get(0)?,
                object_id: if with_object { Some(r.get(1)?) } else { None },
            })
        });
        Ok(rows.and_then(|rows| rows.collect()).unwrap_or_default())
    }

    /// Whether a phrase is in the index.
    pub(crate) fn has_subject(&self, subject: &str) -> rusqlite::Result<bool> {
        let partial = is_partial(subject);
        let subject = fts_token(subject);
        if subject.trim().is_empty() {
            return Ok(false);
        }
        let query = if partial {
            format!("\"{subject}\" OR \"{subject}\"*")
        } else {
            format!("\"{subject}\"")
        };
        self.query_bool(
            HAS_SUBJECT_AUTOCOMPLETE,
            named_params! { "$subject": query },
        )
    }

    pub(crate) fn match_subject_distinct_subject_ids(
        &self,
        subject: &str,
    ) -> rusqlite::Result<Vec<Row>> {
        if subject.trim().is_empty() {
            return Ok(Vec::new());
        }
        if is_partial(subject) {
            let subject = fts_token(subject);
            if subject.trim().is_empty() {
                return Ok(Vec::new());
            }
            let query = format!("\"{subject}\" OR \"{subject}\"*");
            self.query_all(
                MATCH_SUBJECT_AUTOCOMPLETE_DISTINCT_SUBJECT_IDS,
                named_params! { "$subject": query, "$limit": MAX_RESULTS },
                false,
            )
        } else {
            self.query_all(
                MATCH_SUBJECT_DISTINCT_SUBJECT_IDS,
                named_params! { "$subject": subject, "$limit": MAX_RESULTS },
                false,
            )
        }
    }

    /// The ids of the documents with a name that starts with `subject` (normalized).
    pub(crate) fn starting_with(&self, subject: &str) -> rusqlite::Result<Vec<i64>> {
        let subject = fts_token(subject);
        if subject.trim().is_empty() {
            return Ok(Vec::new());
        }
        // More than `MAX_RESULTS`: the SQL orders by id, and the caller wants the largest communes.
        let args = named_params! { "$subject": format!("\"{subject}\"*"), "$limit": 10_000 };
        let rows = self.query_all(MATCH_SUBJECT_AUTOCOMPLETE_DISTINCT_SUBJECT_IDS, args, false)?;
        Ok(rows.iter().map(|r| r.subject_id).collect())
    }

    pub(crate) fn match_subject_object(
        &self,
        subject: &str,
        object: &str,
    ) -> rusqlite::Result<Vec<Row>> {
        if subject.trim().is_empty() || object.trim().is_empty() {
            return Ok(Vec::new());
        }
        if is_partial(object) {
            let object = fts_token(object);
            if object.trim().is_empty() || self.has_too_many_combinations(subject, &object)? {
                return Ok(Vec::new());
            }
            let like = format!("{object}%");
            self.query_all(
                MATCH_SUBJECT_OBJECT_AUTOCOMPLETE,
                named_params! { "$subject": subject, "$object": like, "$limit": MAX_RESULTS },
                true,
            )
        } else {
            if self.has_too_many_combinations(subject, object)? {
                return Ok(Vec::new());
            }
            self.query_all(
                MATCH_SUBJECT_OBJECT,
                named_params! { "$subject": subject, "$object": object, "$limit": MAX_RESULTS },
                true,
            )
        }
    }

    fn has_too_many_combinations(&self, subject: &str, object: &str) -> rusqlite::Result<bool> {
        let mut stmt = self.db.prepare_cached(COUNT_TOKENS.trim())?;
        let mut combinations = 1f64;
        for token in [subject, object] {
            let cnt: i64 = stmt.query_row(
                named_params! { "$token_quoted": format!("\"{token}\"") },
                |r| r.get(0),
            )?;
            combinations *= cnt as f64;
        }
        Ok(combinations >= 1e6)
    }

    pub(crate) fn match_subject_object_geom_intersects(
        &self,
        subject: &str,
        object: &str,
    ) -> rusqlite::Result<Vec<Row>> {
        if subject.trim().is_empty() || object.trim().is_empty() {
            return Ok(Vec::new());
        }
        let (sql, object) = if is_partial(object) {
            let object = fts_token(object);
            if object.trim().is_empty() {
                return Ok(Vec::new());
            }
            (MATCH_SUBJECT_OBJECT_GEOM_INTERSECTS_AUTOCOMPLETE, object)
        } else {
            (MATCH_SUBJECT_OBJECT_GEOM_INTERSECTS, object.to_string())
        };
        if self.has_too_many_combinations(subject, &object)? {
            return Ok(Vec::new());
        }
        // The autocomplete SQL of the JS has a syntax error ("near JOIN"), so this
        // `prepare` fails as in the JS, and the search fails with it.
        self.query_all(
            sql,
            named_params! {
                "$subject": subject,
                "$object": object,
                "$subject_quoted": format!("\"{subject}\""),
                "$object_quoted": format!("\"{object}\""),
                "$threshold": RTREE_THRESHOLD,
                "$limit": MAX_RESULTS,
            },
            true,
        )
    }
}
