//! **golden**: the Rust shaping of raw readings equals what the Python PsutilStats produces.
//! The recordings are frozen data from the Python companion 0.1.0; their script (`record.py`) was deleted in M4 step 7.

use bureau_core::testing::{assert_json_eq, golden_dir};
use bureau_providers::net::{Counters, net_rate};
use bureau_providers::stats::*;
use serde_json::Value;

// NOTE: this proves the shaping and rounding only. On Windows the real CPU figure comes from
// PDH `% Processor Utility` (Task Manager's number, which counts the clock speed), not from
// psutil's time-based `cpu_percent`, so it does not prove CPU parity with the Python companion.
#[test]
fn raw_readings_shape_like_python() {
    let text = std::fs::read_to_string(golden_dir().join("stats.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(cases.len() >= 5);
    for case in cases {
        let i = &case["input"];
        let u = |v: &Value| v.as_u64().unwrap();
        let (mem, disk) = (&i["mem"], &i["disk"]);
        let (before, after, dt) = (&i["net"][0], &i["net"][1], i["net"][2].as_f64().unwrap());
        let got = Stats {
            cpu: Some(Cpu {
                load: Some(shape_cpu(i["cpu"].as_f64().unwrap())),
                temp: None,
            }),
            ram: Some(shape_ram(u(&mem[0]), u(&mem[1]))),
            disk: Some(shape_disk(u(&disk[0]), u(&disk[1]))),
            // One interface carrying psutil's totals: (received, sent) before and after.
            net: Some(net_rate(
                &Counters::from([(0, (u(&before[1]), u(&before[0])))]),
                &Counters::from([(0, (u(&after[1]), u(&after[0])))]),
                dt,
            )),
            gpu: None,
        };
        assert_json_eq(&Value::Object(got.to_data()), &case["expected"]);
    }
}
