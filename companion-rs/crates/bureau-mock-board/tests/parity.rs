//! The Rust and the Python mock board give the same verdict on the same message.
//!
//! TEMPORARY: this test exists only while `companion/src/bureau/tools/mock_board.py` does. It is
//! deleted together with the Python companion in M4 step 7. Until then it is what keeps the
//! hand-written Rust checks honest against the reference they were ported from. It needs uv, so
//! it is `#[ignore]`: run it with `cargo test -p bureau-mock-board -- --include-ignored`.
//!
//! What it does: takes every example message in `protocol/fixtures/`, and from each one a set of
//! damaged copies (each value, at every depth, replaced by a handful of wrong ones, and each
//! key or item removed), runs the Python board's `CHECKS` over all of them in one subprocess and
//! the Rust ones in process, and requires that the two accept and reject exactly the same
//! messages. The fixtures themselves also have to pass or fail as `TOLERATED` says, on both.

mod common;

use std::collections::BTreeSet;
use std::process::Command;

use bureau_mock_board::board::decode;
use bureau_mock_board::checks::check_for;
use serde_json::{Map, Value, json};

const SCRIPT: &str = r#"
import json, sys
from bureau.tools.mock_board import CHECKS
cases = json.load(open(sys.argv[1], encoding="utf-8"))
out = []
for kind, data in cases:
    try:
        out.append(len(CHECKS[kind](data)))
    except Exception as e:                      # a crash is a verdict of its own
        out.append("crash: %s: %s" % (type(e).__name__, e))
print("PARITY " + json.dumps(out))
"#;

/// What replaces a value: wrong types, edges of the ranges the checks use, odd shapes.
fn junk(original: &Value) -> Vec<Value> {
    let mut v = vec![
        json!(null),
        json!(true),
        json!(false),
        json!(0),
        json!(-1),
        json!(1),
        json!(7),
        json!(101),
        json!(2000),
        json!(9001),
        json!(1.5),
        json!(3.0),
        json!(1_000_000_000),
        json!(1_000_000_001u64),
        json!(""),
        json!("x"),
        json!("#00ff00"),
        json!("#00FF0"),
        json!("up"),
        json!("2026-01-01"),
        json!("a1b2c3d4"),
        json!("0123401"),
        json!([]),
        json!({}),
        json!([1]),
        json!(["a"]),
        json!({"a": 1}),
    ];
    if original.is_string() {
        for n in [7, 8, 15, 16, 23, 24, 31, 32, 47, 48, 150, 151] {
            v.push(Value::from("x".repeat(n)));
        }
        v.push(Value::from("\u{e9}".repeat(12)));
        v.push(Value::from("a\tb"));
    }
    v
}

/// Every path to a value inside `v` (an object key or an array index at each step).
fn paths(v: &Value, here: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                here.push(k.clone());
                out.push(here.clone());
                paths(x, here, out);
                here.pop();
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                here.push(i.to_string());
                out.push(here.clone());
                paths(x, here, out);
                here.pop();
            }
        }
        _ => {}
    }
}

fn slot<'a>(v: &'a mut Value, path: &[String]) -> &'a mut Value {
    let mut cur = v;
    for step in path {
        cur = match cur {
            Value::Object(o) => o.get_mut(step).unwrap(),
            Value::Array(a) => &mut a[step.parse::<usize>().unwrap()],
            _ => unreachable!(),
        };
    }
    cur
}

fn remove(v: &mut Value, path: &[String]) {
    let (last, parent) = path.split_last().unwrap();
    match slot(v, parent) {
        Value::Object(o) => {
            o.shift_remove(last);
        }
        Value::Array(a) => {
            a.remove(last.parse::<usize>().unwrap());
        }
        _ => unreachable!(),
    }
}

struct Case {
    name: String,
    kind: String,
    data: Value,
}

fn corpus() -> Vec<Case> {
    let mut cases = vec![];
    for (key, path) in common::files() {
        let raw = std::fs::read_to_string(path).unwrap();
        let (kind, data) = decode(&raw).unwrap();
        let data = Value::Object(data);
        cases.push(Case {
            name: key.clone(),
            kind: kind.clone(),
            data: data.clone(),
        });
        let mut all = vec![];
        paths(&data, &mut vec![], &mut all);
        for p in &all {
            let mut gone = data.clone();
            remove(&mut gone, p);
            cases.push(Case {
                name: format!("{key} without {}", p.join(".")),
                kind: kind.clone(),
                data: gone,
            });
            let original = slot(&mut data.clone(), p).clone();
            for j in junk(&original) {
                let mut damaged = data.clone();
                *slot(&mut damaged, p) = j.clone();
                cases.push(Case {
                    name: format!("{key} {} = {j}", p.join(".")),
                    kind: kind.clone(),
                    data: damaged,
                });
            }
        }
    }
    cases
}

#[test]
#[ignore = "needs uv and the Python mock board; deleted with Python in M4 step 7"]
fn rust_and_python_boards_give_the_same_verdicts() {
    let cases = corpus();
    assert!(cases.len() > 10_000, "only {} cases", cases.len());

    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("cases.json");
    let wire: Vec<Value> = cases.iter().map(|c| json!([c.kind, c.data])).collect();
    std::fs::write(&file, serde_json::to_vec(&wire).unwrap()).unwrap();
    let script = tmp.path().join("verdicts.py");
    std::fs::write(&script, SCRIPT).unwrap();

    let companion = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../companion");
    let out = Command::new(std::env::var("UV").unwrap_or_else(|_| "uv".into()))
        .args(["run", "--project"])
        .arg(&companion)
        .arg("python")
        .arg(&script)
        .arg(&file)
        .output()
        .expect("start uv");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .find_map(|l| l.strip_prefix("PARITY "))
        .unwrap_or_else(|| {
            panic!(
                "the Python board gave no verdicts ({}):\n{stdout}\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            )
        });
    let python: Vec<Value> = serde_json::from_str(line).unwrap();
    assert_eq!(python.len(), cases.len(), "one verdict per case");

    let mut disagreements = vec![];
    let (mut accepted, mut rejected) = (0, 0);
    let mut kinds_seen = BTreeSet::new();
    let mut count_differs = 0;
    for (c, py) in cases.iter().zip(&python) {
        let rust = check_for(&c.kind).unwrap()(c.data.as_object().unwrap_or(&Map::new()));
        kinds_seen.insert(c.kind.clone());
        if rust.is_empty() {
            accepted += 1;
        } else {
            rejected += 1;
        }
        match py {
            Value::Number(n) => {
                let n = n.as_u64().unwrap() as usize;
                if (n == 0) != rust.is_empty() {
                    disagreements.push(format!(
                        "{}\n    rust: {rust:?}\n    python: {n} problem(s)",
                        c.name
                    ));
                } else if n != rust.len() {
                    count_differs += 1;
                }
            }
            crash => disagreements.push(format!(
                "{}\n    rust: {rust:?}\n    python: {crash}",
                c.name
            )),
        }
    }
    println!(
        "{} cases over {} types: {accepted} accepted, {rejected} rejected, {} differ in how many \
         problems they list (not a verdict), {} disagree",
        cases.len(),
        kinds_seen.len(),
        count_differs,
        disagreements.len()
    );
    assert!(
        accepted > 1000 && rejected > 1000,
        "the corpus must have both kinds"
    );

    // The fixtures themselves, as test_fixtures.py reads them (common::TOLERATED).
    for (key, want) in common::TOLERATED {
        let at = cases.iter().position(|c| c.name == *key).unwrap();
        let rust = check_for(&cases[at].kind).unwrap()(cases[at].data.as_object().unwrap());
        assert!(
            !rust.is_empty() && rust.iter().all(|p| p.contains(want)),
            "{key}: {rust:?}"
        );
        assert!(
            python[at].as_u64().unwrap() > 0,
            "{key}: the Python board accepts it"
        );
    }

    assert!(
        disagreements.is_empty(),
        "{} message(s) the two boards judge differently; first {}:\n{}",
        disagreements.len(),
        disagreements.len().min(25),
        disagreements
            .iter()
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
