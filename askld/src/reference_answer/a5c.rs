//! THE NOTES OF UNIT A5c HELD AGAINST THE ORACLE.  Ignored: it reads a list
//! of notes (one JSON object per line: `fixture`, `query`, `own`,
//! `neighbour`, `id`) from `ASKL_A5C_IN` and writes, per line, whether the
//! note is true under each reading ([`super::note_truth`]) to
//! `ASKL_A5C_OUT`.  The lists come from the corpus comparison of the two
//! executors (`a5.rs`, `ASKL_A5_OUT`).

use super::note_truth;
use serde_json::json;
use std::io::Write as _;

#[test]
#[ignore = "unit A5c's note truths: reads ASKL_A5C_IN, writes ASKL_A5C_OUT"]
fn the_notes_held_against_the_oracle() {
    let input = std::env::var("ASKL_A5C_IN").expect("ASKL_A5C_IN");
    let output = std::env::var("ASKL_A5C_OUT").expect("ASKL_A5C_OUT");
    let mut out = std::fs::File::create(output).unwrap();
    for line in std::fs::read_to_string(input).unwrap().lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let s = |k: &str| v[k].as_str().unwrap().to_string();
        let truth = note_truth(&s("fixture"), &s("query"), &s("own"), &s("neighbour"));
        let line = match truth {
            Ok(t) => json!({
                "id": v["id"],
                "pairs": t.len(),
                "literal": t.iter().map(|x| x.literal).collect::<Vec<_>>(),
                "halves": t.iter().map(|x| x.halves).collect::<Vec<_>>(),
                "found_nothing": t.iter().map(|x| x.found_nothing).collect::<Vec<_>>(),
            }),
            Err(e) => json!({ "id": v["id"], "error": e.to_string() }),
        };
        writeln!(out, "{line}").unwrap();
    }
}
