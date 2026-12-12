use std::fs;
use std::path::PathBuf;

use bureau_core::protocol::Message;

fn fixtures_dir() -> PathBuf {
    bureau_core::manifest_dir!().join("../../../protocol/fixtures")
}

#[test]
fn every_fixture_decodes_and_round_trips() {
    let mut count = 0;
    for kind_dir in fs::read_dir(fixtures_dir()).unwrap() {
        let kind_dir = kind_dir.unwrap().path();
        // tls: certificates; board: what the board sends (tests/board_fixtures.rs)
        if !kind_dir.is_dir()
            || ["tls", "board"].contains(&kind_dir.file_name().unwrap().to_str().unwrap())
        {
            continue;
        }
        let kind = kind_dir.file_name().unwrap().to_str().unwrap().to_string();
        for file in fs::read_dir(&kind_dir).unwrap() {
            let path = file.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let raw = fs::read_to_string(&path).unwrap();
            let m = Message::decode(&raw).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(m.kind, kind, "{}", path.display());
            assert_eq!(
                Message::decode(&m.encode()).unwrap(),
                m,
                "{}",
                path.display()
            );
            count += 1;
        }
    }
    assert!(count >= 40, "only {count} fixtures found: wrong folder?");
}
