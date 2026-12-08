//! The audit log's tamper-evidence: the hash chain links, detects an edit, and
//! survives rotation and pruning, so a verified log stays verifiable after the
//! housekeeping that keeps it small.

use super::*;

fn temp_dir() -> (PathBuf, String) {
  let dir =
    crate::test_support::test_temp_root().join(format!("audit-test-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(&dir).unwrap();
  let s = dir.to_string_lossy().to_string();
  (dir, s)
}

#[test]
fn test_record_and_reload() {
  let (dir, dir_str) = temp_dir();

  let mut log = AuditLog::load(&dir_str, 0, 0);
  log.record("token_created", "tester", "1.2.3.4", None, "name=test");
  log.record("login_success", "tester", "1.2.3.4", None, "user=aperio");
  assert_eq!(log.recent().len(), 2);

  let log2 = AuditLog::load(&dir_str, 0, 0);
  assert_eq!(log2.recent().len(), 2);
  assert_eq!(log2.recent()[0].event, "token_created");
  assert_eq!(log2.recent()[1].actor_ip, "1.2.3.4");

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_rotation_by_size() {
  let (dir, dir_str) = temp_dir();
  let active = dir.join("audit.jsonl");

  // Tiny threshold: every few events trigger a rotation; keep 2 generations.
  let mut log = AuditLog::load(&dir_str, 300, 2);
  for i in 0..50 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }

  let active_size = std::fs::metadata(&active).map(|m| m.len()).unwrap_or(0);
  assert!(
    active_size < 600,
    "active file should stay near the threshold, got {} bytes",
    active_size
  );
  assert!(dir.join("audit.jsonl.1").exists(), "generation 1 missing");
  assert!(dir.join("audit.jsonl.2").exists(), "generation 2 missing");
  assert!(
    !dir.join("audit.jsonl.3").exists(),
    "generation beyond max_files must be dropped"
  );

  // In-memory ring is unaffected by rotation.
  assert_eq!(log.recent().len(), 50);

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_hash_chain_links_events() {
  let (dir, dir_str) = temp_dir();
  let active = dir.join("audit.jsonl");

  let mut log = AuditLog::load(&dir_str, 0, 0);
  log.record("a", "tester", "1.2.3.4", None, "first");
  log.record("b", "tester", "1.2.3.4", None, "second");
  log.record("c", "tester", "1.2.3.4", None, "third");

  let raw = std::fs::read_to_string(&active).unwrap();
  let lines: Vec<&str> = raw.lines().collect();
  let first: AuditEvent = serde_json::from_str(lines[0]).unwrap();
  assert_eq!(first.prev, GENESIS_HASH);
  let second: AuditEvent = serde_json::from_str(lines[1]).unwrap();
  assert_eq!(second.prev, line_hash(lines[0]));
  assert_eq!(verify_chain(&active).unwrap(), None);

  // Chain continues across a restart.
  let mut log2 = AuditLog::load(&dir_str, 0, 0);
  log2.record("d", "tester", "1.2.3.4", None, "fourth");
  assert_eq!(verify_chain(&active).unwrap(), None);

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_hash_chain_detects_tampering() {
  let (dir, dir_str) = temp_dir();
  let active = dir.join("audit.jsonl");

  let mut log = AuditLog::load(&dir_str, 0, 0);
  for i in 0..5 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }

  let raw = std::fs::read_to_string(&active).unwrap();

  // Modifying a line breaks the next line's prev.
  let tampered = raw.replace("i=2", "i=X");
  std::fs::write(&active, &tampered).unwrap();
  assert_eq!(verify_chain(&active).unwrap(), Some(4));

  // Deleting a line is also detected.
  let deleted: Vec<&str> = raw.lines().filter(|l| !l.contains("i=2")).collect();
  std::fs::write(&active, deleted.join("\n")).unwrap();
  assert_eq!(verify_chain(&active).unwrap(), Some(3));

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_hash_chain_spans_rotation() {
  let (dir, dir_str) = temp_dir();

  let mut log = AuditLog::load(&dir_str, 300, 2);
  for i in 0..20 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }
  // If the last record triggered a rotation the active file does not exist
  // yet; write one more so there is a line to link across the boundary.
  if !dir.join("audit.jsonl").exists() {
    log.record("event", "tester", "1.2.3.4", None, "post-rotation");
  }
  drop(log);

  // Each file's internal chain is intact...
  assert_eq!(verify_chain(&dir.join("audit.jsonl")).unwrap(), None);
  assert_eq!(verify_chain(&dir.join("audit.jsonl.1")).unwrap(), None);
  // ...and the active file's first line links to generation 1's last line.
  let gen1 = std::fs::read_to_string(dir.join("audit.jsonl.1")).unwrap();
  let last_gen1 = gen1.lines().last().unwrap();
  let active = std::fs::read_to_string(dir.join("audit.jsonl")).unwrap();
  let first: AuditEvent = serde_json::from_str(active.lines().next().unwrap()).unwrap();
  assert_eq!(first.prev, line_hash(last_gen1));

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_hash_chain_accepts_pre_chain_lines() {
  let (dir, dir_str) = temp_dir();
  let active = dir.join("audit.jsonl");

  // Simulate a log written before the chain existed (no `prev` field).
  std::fs::write(
    &active,
    "{\"ts\":1,\"timestamp\":\"t\",\"event\":\"old\",\"actor_ip\":\"1.2.3.4\",\"details\":\"legacy\"}\n",
  )
  .unwrap();
  assert_eq!(verify_chain(&active).unwrap(), None);

  // New events chain onto the legacy line.
  let mut log = AuditLog::load(&dir_str, 0, 0);
  log.record("new", "tester", "1.2.3.4", None, "chained");
  assert_eq!(verify_chain(&active).unwrap(), None);
  assert_eq!(log.recent().len(), 2);

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_rotation_zero_files_truncates() {
  let (dir, dir_str) = temp_dir();
  let mut log = AuditLog::load(&dir_str, 200, 0);
  for i in 0..20 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }
  let active_size = std::fs::metadata(dir.join("audit.jsonl"))
    .map(|m| m.len())
    .unwrap_or(0);
  assert!(active_size < 400, "got {} bytes", active_size);
  assert!(!dir.join("audit.jsonl.1").exists());
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_prune_older_than_keeps_chain_verifiable() {
  let dir =
    crate::test_support::test_temp_root().join(format!("audit-prune-{}", uuid::Uuid::new_v4()));
  let _ = std::fs::create_dir_all(&dir);
  let dir_str = dir.to_string_lossy().to_string();

  let mut log = AuditLog::load(&dir_str, 0, 3);
  for i in 0..6 {
    log.record(&format!("event_{i}"), "system", "-", None, "d");
  }
  // Age the first 3 lines in place so a cutoff can bite (events were just
  // written with the current timestamp).
  let path = dir.join("audit.jsonl");
  let raw = std::fs::read_to_string(&path).unwrap();
  let now = crate::store::tokens::now_secs();
  // Only the doomed lines are rewritten; the surviving suffix keeps its
  // exact byte form so its hash chain stays intact after the prune.
  let aged: Vec<String> = raw
    .lines()
    .enumerate()
    .map(|(i, l)| {
      if i < 3 {
        let mut ev: serde_json::Value = serde_json::from_str(l).unwrap();
        ev["ts"] = serde_json::json!(now - 10 * 24 * 3600);
        serde_json::to_string(&ev).unwrap()
      } else {
        l.to_string()
      }
    })
    .collect();
  std::fs::write(&path, format!("{}\n", aged.join("\n"))).unwrap();

  let mut log = AuditLog::load(&dir_str, 0, 3);
  let removed = log.prune_older_than(now - 24 * 3600);
  assert_eq!(removed, 3);

  let raw = std::fs::read_to_string(&path).unwrap();
  assert_eq!(raw.lines().count(), 3);
  // The surviving suffix still verifies (first line exempt by design).
  assert_eq!(verify_chain(&path).unwrap(), None);

  // Idempotent: nothing left to prune.
  assert_eq!(log.prune_older_than(now - 24 * 3600), 0);
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_load_continues_chain_from_rotated_generation() {
  // A restart right after a rotation leaves an empty/absent active file; the
  // chain must resume from the newest rotated generation, not restart.
  let (dir, dir_str) = temp_dir();
  let active = dir.join("audit.jsonl");

  let mut log = AuditLog::load(&dir_str, 0, 0);
  log.record("a", "tester", "1.2.3.4", None, "first");
  log.record("b", "tester", "1.2.3.4", None, "second");
  drop(log);

  // Simulate the active file having been rotated away to generation 1.
  std::fs::rename(&active, dir.join("audit.jsonl.1")).unwrap();

  // Reload with no active file: last_hash comes from generation 1's last line.
  let mut log2 = AuditLog::load(&dir_str, 0, 0);
  log2.record("c", "tester", "1.2.3.4", None, "third");

  let gen1 = std::fs::read_to_string(dir.join("audit.jsonl.1")).unwrap();
  let last_gen1 = gen1.lines().last().unwrap();
  let active_raw = std::fs::read_to_string(&active).unwrap();
  let first: AuditEvent = serde_json::from_str(active_raw.lines().next().unwrap()).unwrap();
  assert_eq!(first.prev, line_hash(last_gen1));

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_recent_ring_evicts_oldest() {
  // The in-memory ring is capped; older events fall off the front.
  let (dir, dir_str) = temp_dir();
  let mut log = AuditLog::load(&dir_str, 0, 0);
  for i in 0..(AUDIT_RECENT_CAP + 5) {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }
  assert_eq!(log.recent().len(), AUDIT_RECENT_CAP);
  // The very first event was evicted; the newest is retained.
  assert_eq!(log.recent().last().unwrap().details, "i=204");
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_verify_flags_broken_rotated_generation() {
  let (dir, dir_str) = temp_dir();
  // Small threshold so several rotated generations accumulate.
  let mut log = AuditLog::load(&dir_str, 250, 5);
  for i in 0..30 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }
  let gen1 = dir.join("audit.jsonl.1");
  assert!(gen1.exists(), "expected a rotated generation to exist");

  // Tamper the first line of generation 1 so the next line's `prev` breaks.
  let raw = std::fs::read_to_string(&gen1).unwrap();
  let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
  assert!(
    lines.len() >= 2,
    "rotated generation needs >=2 lines to detect"
  );
  let mut ev: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
  ev["details"] = serde_json::json!("tampered");
  lines[0] = serde_json::to_string(&ev).unwrap();
  std::fs::write(&gen1, format!("{}\n", lines.join("\n"))).unwrap();

  let broken = log.verify();
  assert!(
    broken.iter().any(|(name, _)| name == "audit.jsonl.1"),
    "verify() should flag the tampered rotated generation, got {:?}",
    broken
  );
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_prune_deletes_old_rotated_generations() {
  let (dir, dir_str) = temp_dir();
  let mut log = AuditLog::load(&dir_str, 250, 5);
  for i in 0..30 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }
  drop(log);

  let now = crate::store::tokens::now_secs();
  // Age every rotated generation well past the cutoff so they get dropped.
  let mut aged_lines = 0usize;
  for n in 1..=5 {
    let gen_path = dir.join(format!("audit.jsonl.{n}"));
    let Ok(raw) = std::fs::read_to_string(&gen_path) else {
      break;
    };
    let aged: Vec<String> = raw
      .lines()
      .map(|l| {
        aged_lines += 1;
        let mut ev: serde_json::Value = serde_json::from_str(l).unwrap();
        ev["ts"] = serde_json::json!(now - 10 * 24 * 3600);
        serde_json::to_string(&ev).unwrap()
      })
      .collect();
    std::fs::write(&gen_path, format!("{}\n", aged.join("\n"))).unwrap();
  }
  assert!(aged_lines > 0, "expected rotated generations to age");
  assert!(dir.join("audit.jsonl.1").exists());

  let mut log = AuditLog::load(&dir_str, 250, 5);
  let removed = log.prune_older_than(now - 24 * 3600);
  assert_eq!(
    removed, aged_lines,
    "all aged rotated lines should be pruned"
  );
  assert!(
    !dir.join("audit.jsonl.1").exists(),
    "the aged rotated generation should be deleted whole"
  );
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_verify_chain_flags_unparseable_line() {
  let (dir, _dir_str) = temp_dir();
  let path = dir.join("audit.jsonl");
  std::fs::write(&path, "this is not json at all\n").unwrap();
  assert_eq!(verify_chain(&path).unwrap(), Some(1));
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_set_rotation_takes_effect() {
  // Rotation is disabled at load, then enabled via set_rotation; the next
  // events must trigger a rotation once the threshold is crossed.
  let (dir, dir_str) = temp_dir();
  let mut log = AuditLog::load(&dir_str, 0, 2);
  log.record("event", "tester", "1.2.3.4", None, "before");
  assert!(!dir.join("audit.jsonl.1").exists());

  log.set_rotation(200, 2);
  for i in 0..10 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }
  assert!(
    dir.join("audit.jsonl.1").exists(),
    "set_rotation should enable size-based rotation"
  );
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_verify_reports_clean_and_tampered() {
  let (dir, dir_str) = temp_dir();
  let mut log = AuditLog::load(&dir_str, 0, 0);
  for i in 0..4 {
    log.record("event", "tester", "1.2.3.4", None, &format!("i={}", i));
  }
  // A clean log verifies with no broken files.
  assert!(log.verify().is_empty());

  // Tamper with the active file on disk; verify() must flag it by name.
  let active = dir.join("audit.jsonl");
  let raw = std::fs::read_to_string(&active).unwrap();
  std::fs::write(&active, raw.replace("i=2", "i=X")).unwrap();
  let broken = log.verify();
  assert_eq!(broken.len(), 1);
  assert_eq!(broken[0].0, "audit.jsonl");

  let _ = std::fs::remove_dir_all(&dir);
}

// --- search (planned_features #28) ------------------------------------------

#[test]
fn search_reaches_past_the_recent_ring_and_across_rotations() {
  let (dir, dir_str) = temp_dir();
  // More events than the 200-entry ring holds, so the needle is only
  // reachable from the files, and a rotation threshold that produces several
  // generations while keeping enough of them that retention is not what the
  // search is fighting.
  let mut log = AuditLog::load(&dir_str, 20_000, 20);
  for i in 0..300 {
    log.record("noise", "tester", "1.2.3.4", None, &format!("i={i}"));
  }
  log.record(
    "token_created",
    "alice",
    "10.0.0.1",
    None,
    "name=deploy-key",
  );
  for i in 0..300 {
    log.record("noise", "tester", "1.2.3.4", None, &format!("j={i}"));
  }

  let by_event = log.search(
    &AuditFilter {
      event: Some("token_created".into()),
      ..Default::default()
    },
    50,
  );
  assert_eq!(
    by_event.len(),
    1,
    "the needle is found despite the ring cap"
  );
  assert_eq!(by_event[0].actor, "alice");

  let by_actor = log.search(
    &AuditFilter {
      actor: Some("alice".into()),
      ..Default::default()
    },
    50,
  );
  assert_eq!(by_actor.len(), 1);

  // A substring search covers the details, and is case-insensitive.
  let by_text = log.search(
    &AuditFilter {
      contains: Some("DEPLOY-KEY".into()),
      ..Default::default()
    },
    50,
  );
  assert_eq!(by_text.len(), 1);

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_respects_the_limit_and_returns_newest_first() {
  let (dir, dir_str) = temp_dir();
  let mut log = AuditLog::load(&dir_str, 0, 0);
  for i in 0..20 {
    log.record("thing", "tester", "1.2.3.4", None, &format!("n={i}"));
  }
  let found = log.search(&AuditFilter::default(), 5);
  assert_eq!(found.len(), 5, "the cap is honored");
  assert_eq!(
    found[0].details, "n=19",
    "the newest event comes first, which is what a log reader expects"
  );
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_time_range_is_inclusive_on_both_ends() {
  let (dir, dir_str) = temp_dir();
  let mut log = AuditLog::load(&dir_str, 0, 0);
  log.record("a", "tester", "1.2.3.4", None, "one");
  let ts = log.recent()[0].ts;

  // The event's own second is inside a range that starts and ends on it.
  assert_eq!(
    log
      .search(
        &AuditFilter {
          from_ts: Some(ts),
          to_ts: Some(ts),
          ..Default::default()
        },
        10
      )
      .len(),
    1
  );
  // One second past the end excludes it.
  assert!(
    log
      .search(
        &AuditFilter {
          from_ts: Some(ts + 1),
          ..Default::default()
        },
        10
      )
      .is_empty()
  );
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_filter_reports_itself_empty_so_the_ring_can_be_used() {
  assert!(AuditFilter::default().is_empty());
  assert!(
    !AuditFilter {
      event: Some("x".into()),
      ..Default::default()
    }
    .is_empty()
  );
}

// ---------------------------------------------------------------------------
// The dashboard's event filter knows every event this server records
// ---------------------------------------------------------------------------

/// Event names the filter deliberately omits, with the reason.
///
/// Empty today. It exists so that omitting one is a decision somebody wrote
/// down rather than a name that fell out of the list unnoticed.
const FILTER_EXEMPT: &[(&str, &str)] = &[];

#[test]
fn every_audit_event_is_offered_by_the_dashboard_filter() {
  // The audit API matches `event` exactly, so an event missing from the
  // dashboard's list cannot be filtered for at all. A hand-kept list would be
  // right on the day it was written and wrong at the next release, and the
  // missing name would be the newest one, which is exactly the one somebody
  // is looking for. So the list is checked against this server's own sources.
  fn walk(dir: &std::path::Path, out: &mut std::collections::BTreeSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
      return;
    };
    for entry in entries.flatten() {
      let path = entry.path();
      if path.is_dir() {
        walk(&path, out);
      } else if path.extension().is_some_and(|e| e == "rs")
        && !path.to_string_lossy().contains("_tests")
        && let Ok(text) = std::fs::read_to_string(&path)
      {
        // `state.audit("name", ...)`, and the `audit_in` / `audit_session`
        // spellings, across a line break. The call has to open immediately
        // after the name: searching for the next `(` anywhere would follow a
        // mention of `.audit` in a comment to whatever call came next, which
        // is how this first read an environment variable as an event name.
        for (i, _) in text.match_indices(".audit") {
          let rest = &text[i + ".audit".len()..];
          let Some(open) = ["(", "_in(", "_session("]
            .iter()
            .find(|suffix| rest.starts_with(*suffix))
            .map(|suffix| suffix.len() - 1)
          else {
            continue;
          };
          let after = rest[open + 1..].trim_start();
          if let Some(stripped) = after.strip_prefix('"')
            && let Some(end) = stripped.find('"')
          {
            out.insert(stripped[..end].to_string());
          }
        }
      }
    }
  }
  let mut found = std::collections::BTreeSet::new();
  walk(std::path::Path::new("src"), &mut found);
  // The ones that reach `audit` through a variable, named at their own call
  // sites rather than at the audit call.
  for dynamic in [
    "alert_triggered",
    "alert_resolved",
    "maintenance_on",
    "maintenance_off",
    "client_enabled",
    "client_disabled",
    "scaling_requested",
    "scaling_failed",
  ] {
    found.insert(dynamic.to_string());
  }
  assert!(
    found.len() > 50,
    "only {} event names found; the scan is looking in the wrong place",
    found.len()
  );

  let listed = std::fs::read_to_string("../aperio-dashboard/src/lib/auditEvents.ts")
    .expect("the dashboard's event list");
  let missing: Vec<&String> = found
    .iter()
    .filter(|name| {
      !listed.contains(&format!("'{name}'"))
        && !FILTER_EXEMPT.iter().any(|(exempt, _)| exempt == name)
    })
    .collect();
  assert!(
    missing.is_empty(),
    "audit events the dashboard filter cannot select (add them to \
     aperio-dashboard/src/lib/auditEvents.ts, or exempt them with a reason in FILTER_EXEMPT):\n  {}",
    missing
      .iter()
      .map(|s| s.as_str())
      .collect::<Vec<_>>()
      .join("\n  ")
  );
}

/// `docs/06-operations-and-observability.md` carries the whole catalogue of audit events, and a
/// catalogue kept by hand is right on the day it is written. This checks it
/// from the side whose change breaks it (CLAUDE.md rule 25): every event the
/// server records has to be named in the docs table too.
#[test]
fn every_audit_event_is_in_the_observability_docs() {
  let doc = std::fs::read_to_string("../docs/06-operations-and-observability.md")
    .expect("docs/06-operations-and-observability.md");
  let listed = std::fs::read_to_string("../aperio-dashboard/src/lib/auditEvents.ts")
    .expect("the dashboard's event list");
  // The dashboard list is already proven complete by the test above, so it
  // is the enumeration here; scanning the sources twice would be two copies
  // of the same walk.
  let missing: Vec<&str> = listed
    .split('\'')
    .filter(|piece| {
      !piece.is_empty()
        && piece.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && piece.contains('_')
        && !doc.contains(&format!("`{piece}`"))
    })
    .collect();
  assert!(
    missing.is_empty(),
    "audit events not named in docs/06-operations-and-observability.md (add them to the catalogue table there):\n  {}",
    missing.join("\n  ")
  );
}
