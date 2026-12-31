//! Port of `lib/TokenIndex.js` and `lib/Database.js`: the token and lineage tables in SQLite.
//!
//! The index stays in SQLite (in memory) so that the FTS5 `unicode61` tokenizer, `LIKE`
//! and the `rtree` give the same matches as the JS service, which executes the same SQL.

use rusqlite::{Connection, params};

use crate::wof::Token;

pub(crate) struct TokenIndex<'a> {
    pub(crate) db: &'a Connection,
}

impl TokenIndex<'_> {
    pub(crate) fn open_in_memory() -> rusqlite::Result<Connection> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE lineage( id INTEGER, pid INTEGER );
             CREATE INDEX IF NOT EXISTS lineage_cover_idx ON lineage(id, pid);
             CREATE TABLE tokens( id INTEGER, lang STRING, tag STRING, token STRING );
             CREATE INDEX IF NOT EXISTS tokens_cover_idx ON tokens(id, lang, tag);
             CREATE INDEX IF NOT EXISTS tokens_token_idx ON tokens(token, id);
             CREATE VIRTUAL TABLE fulltext USING fts5( token, tokenize=\"unicode61 remove_diacritics 0 tokenchars '_'\", prefix='1 2 3 4 5 6 7 8 9 10 11 12', columnsize=0);
             CREATE VIRTUAL TABLE IF NOT EXISTS rtree USING rtree( id, minX, maxX, minY, maxY, minZ, maxZ );",
        )?;
        Ok(db)
    }

    pub(crate) fn set_lineage(&self, id: i64, pids: &[i64]) -> rusqlite::Result<()> {
        let mut stmt = self.db.prepare_cached("INSERT INTO lineage ( id, pid ) VALUES ( ?1, ?2 )")?;
        for pid in pids {
            stmt.execute(params![id, pid])?;
        }
        Ok(())
    }

    pub(crate) fn set_tokens(&self, id: i64, tokens: &[Token]) -> rusqlite::Result<()> {
        let mut stmt = self.db.prepare_cached("INSERT INTO tokens ( id, lang, tag, token ) VALUES ( ?1, ?2, ?3, ?4 )")?;
        for t in tokens {
            stmt.execute(params![id, t.lang, t.tag, t.body])?;
        }
        Ok(())
    }

    /// The rtree row of a document, as the `rtree_insert_trigger` of `lib/DocStore.js` computes it.
    pub(crate) fn set_rtree(&self, id: i64, bbox: Option<&str>, rank: (i64, i64)) -> rusqlite::Result<()> {
        let mut parse = self.db.prepare_cached(
            "SELECT json_extract( json( '[' || ?1 || ']' ), '$[0]' ), json_extract( json( '[' || ?1 || ']' ), '$[2]' ),
                    json_extract( json( '[' || ?1 || ']' ), '$[1]' ), json_extract( json( '[' || ?1 || ']' ), '$[3]' )",
        )?;
        let [min_x, max_x, min_y, max_y]: [Option<f64>; 4] = parse.query_row([bbox], |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]))?;
        let mut stmt = self.db.prepare_cached("INSERT INTO rtree ( id, minX, maxX, minY, maxY, minZ, maxZ ) VALUES ( ?1, ?2, ?3, ?4, ?5, ?6, ?7 )")?;
        let (down, up) = (|d: Option<f64>| d.map(rtree_value_down), |d: Option<f64>| d.map(rtree_value_up));
        stmt.execute(params![id, down(min_x), up(max_x), down(min_y), up(max_y), rank.0, rank.1])?;
        Ok(())
    }

    pub(crate) fn populate(&self) -> rusqlite::Result<()> {
        // The WOF names in the language "und" have the old spellings of a village, and some wrong names: "Lancaster" in
        // Lancashire (pelias/whosonfirst#553). A wrong name is the name of another area,
        // but a town and its county can have the same names.
        self.db.execute_batch(
            "DELETE FROM tokens WHERE lang = 'und' AND tag NOT IN ( 'label', 'abbr' ) AND EXISTS (
                SELECT 1 FROM tokens AS t WHERE t.token = tokens.token AND t.id != tokens.id AND ( t.lang != 'und' OR t.tag = 'label' )
                  AND NOT EXISTS ( SELECT 1 FROM lineage AS l WHERE l.id = tokens.id AND l.pid = t.id ) );
             INSERT INTO fulltext(rowid, token) SELECT rowid, REPLACE(token,' ','_') FROM tokens;
             INSERT INTO fulltext(fulltext) VALUES('optimize');",
        )
    }
}

// The rtree keeps 32-bit floats. The SQLite of the JS (better-sqlite3 13.0.3, SQLite 3.53.4)
// rounds a coordinate out with the rule below; the bundled SQLite of rusqlite rounds
// it to the nearest float outside. A float value passes the rtree unchanged.
const RNDTOWARDS: f64 = 1.0 - 1.0 / 8388608.0;
const RNDAWAY: f64 = 1.0 + 1.0 / 8388608.0;

fn rtree_value_down(d: f64) -> f64 {
    let f = d as f32;
    f64::from(if f64::from(f) > d { (d * if d < 0.0 { RNDAWAY } else { RNDTOWARDS }) as f32 } else { f })
}

fn rtree_value_up(d: f64) -> f64 {
    let f = d as f32;
    f64::from(if f64::from(f) < d { (d * if d < 0.0 { RNDTOWARDS } else { RNDAWAY }) as f32 } else { f })
}

#[cfg(test)]
mod tests {
    /// "Santiago" is the name of hundreds of areas: without this, each one is a read of the Object store.
    #[test]
    fn the_index_of_the_names_has_the_ids() {
        let db = super::TokenIndex::open_in_memory().unwrap();
        let plan: String = db.query_row("EXPLAIN QUERY PLAN SELECT DISTINCT id FROM tokens WHERE token = 'santiago' ORDER BY id", [], |r| r.get(3)).unwrap();
        assert!(plan.contains("COVERING INDEX tokens_token_idx"), "{plan}");
    }
}
