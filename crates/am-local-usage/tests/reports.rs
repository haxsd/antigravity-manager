use am_local_usage::{collect, SourceStatus, UsageRange, UsageRoot, UsageRoots, UsageSource};
use chrono::Utc;
use std::fs;

fn temp() -> (tempfile::TempDir, UsageRoots) {
    let temp = tempfile::tempdir().unwrap();
    let roots = UsageRoots {
        antigravity_home: Some(UsageRoot {
            path: temp.path().to_owned(),
            explicit: true,
        }),
    };
    (temp, roots)
}

#[test]
fn shared_transcript_ignores_legacy_only_fields() {
    let (dir, roots) = temp();
    let logs = dir
        .path()
        .join(".gemini/antigravity/brain/demo/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("transcript.jsonl"), r#"{"type":"PLANNER_RESPONSE","created_at":"2026-11-01T04:00:00Z","status":3,"tool_calls":{"old_format":true},"input_tokens":5,"cache_read_tokens":0,"output_tokens":3}"#).unwrap();

    let report = collect(&roots, UsageRange::default(), &Utc).unwrap();
    assert_eq!(report.sources.len(), 1);
    let desktop = &report.sources[0];
    assert_eq!(desktop.source, UsageSource::Antigravity);
    assert_eq!(desktop.status, SourceStatus::Complete);
    assert_eq!(desktop.summary.tokens.total, Some(8));
}
