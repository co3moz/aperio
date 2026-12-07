//! Pins down persistent disk cache survival across restarts, LRU eviction,
//! in-place 304 revalidation without body rewrite, lease-guarded concurrent
//! eviction, and slice parent purging.

use super::*;

fn temp_cache_dir(label: &str) -> PathBuf {
  std::env::temp_dir().join(format!(
    "aperio-disk-cache-{label}-{}",
    uuid::Uuid::new_v4()
  ))
}

fn sample_commit(key: &str, host: &str, uri: &str, len: u64, ttl: Duration) -> DiskCommit {
  DiskCommit {
    key: key.into(),
    parent_key: String::new(),
    slice_index: -1,
    entity_size: len,
    host: host.into(),
    uri: uri.into(),
    status: 200,
    headers: vec![
      ("content-type".into(), "application/octet-stream".into()),
      ("etag".into(), "\"v1\"".into()),
    ],
    body_len: len,
    ttl,
    swr: Duration::ZERO,
    resilient: true,
    revalidate: true,
    surrogate_keys: vec!["tag-a".into()],
    validators: OriginValidators {
      etag: Some("\"v1\"".into()),
      last_modified: None,
    },
  }
}

#[test]
fn disk_entry_survives_reopen_and_cleans_orphan_parts() {
  let dir = temp_cache_dir("reopen");
  let payload = b"persistent-large-payload-bytes";
  {
    let disk = DiskCache::open(dir.clone()).unwrap();
    assert!(disk.insert_bytes(
      payload,
      sample_commit(
        "media.example.com|/file.bin",
        "media.example.com",
        "/file.bin",
        payload.len() as u64,
        Duration::from_secs(600),
      ),
      1024 * 1024,
      1024 * 1024,
    ));
    // Leave an orphan .part file simulating a crash.
    std::fs::write(dir.join("tmp").join("crashed.part"), b"partial").unwrap();
  }

  // Reopen as after a server restart.
  let disk = DiskCache::open(dir.clone()).unwrap();
  assert!(!dir.join("tmp").join("crashed.part").exists());
  match disk.lookup(
    "media.example.com|/file.bin",
    Duration::from_secs(60),
    Duration::from_secs(3600),
    true,
  ) {
    DiskLookup::Fresh(hit) => {
      assert_eq!(hit.tier, CacheTier::Persistent);
      let CacheBody::Disk { lease, len } = hit.body else {
        panic!("expected disk body");
      };
      assert_eq!(len, payload.len() as u64);
      assert_eq!(std::fs::read(lease.path()).unwrap(), payload);
    }
    _ => panic!("expected Fresh hit after restart"),
  }
  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn expired_disk_entry_revalidates_in_place_without_rewriting_body() {
  let dir = temp_cache_dir("reval");
  let disk = DiskCache::open(dir.clone()).unwrap();
  let payload = b"200mb-standin-payload";
  assert!(disk.insert_bytes(
    payload,
    sample_commit(
      "s3.example.com|/bundle.tar",
      "s3.example.com",
      "/bundle.tar",
      payload.len() as u64,
      Duration::ZERO,
    ),
    1024 * 1024,
    1024 * 1024,
  ));

  match disk.lookup(
    "s3.example.com|/bundle.tar",
    Duration::ZERO,
    Duration::from_secs(3600),
    true,
  ) {
    DiskLookup::NeedsRevalidate { origin_etag, .. } => {
      assert_eq!(origin_etag.as_deref(), Some("\"v1\""));
    }
    _ => panic!("expected NeedsRevalidate"),
  }

  let refreshed = disk
    .refresh_revalidated(
      "s3.example.com|/bundle.tar",
      &[("cache-control".into(), "public, max-age=3600".into())],
      Duration::from_secs(3600),
      Duration::ZERO,
    )
    .expect("refresh should succeed");
  assert!(refreshed.revalidated);
  let CacheBody::Disk { lease, .. } = refreshed.body else {
    panic!("expected disk body");
  };
  assert_eq!(std::fs::read(lease.path()).unwrap(), payload);
  assert_eq!(disk.stats().revalidated, 1);

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn active_lease_defers_delete_until_reader_drops() {
  let dir = temp_cache_dir("lease");
  let disk = DiskCache::open(dir.clone()).unwrap();
  let payload = b"streaming-in-progress";
  assert!(disk.insert_bytes(
    payload,
    sample_commit(
      "h|/a",
      "h",
      "/a",
      payload.len() as u64,
      Duration::from_secs(60)
    ),
    1024 * 1024,
    1024 * 1024,
  ));

  let lease = match disk.lookup("h|/a", Duration::ZERO, Duration::from_secs(60), true) {
    DiskLookup::Fresh(hit) => match hit.body {
      CacheBody::Disk { lease, .. } => lease,
      _ => panic!("expected disk body"),
    },
    _ => panic!("expected Fresh"),
  };
  let body_path = lease.path().to_path_buf();

  // Purge while reader holds the lease: file stays readable until lease drops.
  assert_eq!(disk.purge_host("h"), 1);
  assert!(body_path.exists());
  assert_eq!(std::fs::read(&body_path).unwrap(), payload);

  drop(lease);
  assert!(!body_path.exists());

  let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lru_eviction_and_parent_purge_enforce_budget() {
  let dir = temp_cache_dir("evict");
  let disk = DiskCache::open(dir.clone()).unwrap();
  // Budget 100 bytes: three 40-byte entries cannot all stay; oldest is evicted.
  for i in 0..3 {
    let key = format!("h|/{i}");
    assert!(disk.insert_bytes(
      &[i as u8; 40],
      sample_commit(&key, "h", &format!("/{i}"), 40, Duration::from_secs(60)),
      100,
      100,
    ));
    std::thread::sleep(Duration::from_millis(5));
  }
  assert!(disk.stats().bytes <= 100);
  assert_eq!(disk.stats().entries, 2);

  // Slice parent purge removes all slices of one parent.
  for idx in 0..2 {
    let mut c = sample_commit(
      &format!("parent|slice:40:{idx}"),
      "h",
      "/vid.mp4",
      20,
      Duration::from_secs(60),
    );
    c.parent_key = "parent".into();
    c.slice_index = idx;
    c.entity_size = 40;
    assert!(disk.insert_bytes(&[9u8; 20], c, 1024, 1024));
  }
  assert_eq!(disk.slice_group_meta("parent").unwrap().entity_size, 40);
  assert_eq!(disk.purge_parent("parent"), 2);
  assert!(disk.slice_group_meta("parent").is_none());

  let _ = std::fs::remove_dir_all(&dir);
}
