//! Pins down streaming tee-to-cache behavior: memory buffering, auto
//! spill-to-disk across the memory threshold, incremental SHA-256 ETag, and
//! automatic `.part` cleanup on drop/overflow.

use super::super::policy::synthesize_etag;
use super::*;

fn tmp_root(label: &str) -> PathBuf {
  let root = std::env::temp_dir().join(format!("aperio-tee-{label}-{}", uuid::Uuid::new_v4()));
  std::fs::create_dir_all(root.join("tmp")).unwrap();
  root
}

#[tokio::test]
async fn auto_tee_stays_in_memory_under_limit_and_spills_to_disk_over_limit() {
  let root = tmp_root("auto");

  // Small payload stays in memory.
  let mut small = CacheTeeWriter::auto(16, &root, 1024, true);
  small.write_chunk(b"hello ").await;
  small.write_chunk(b"world").await;
  match small.finish().await {
    TeeFinished::Memory {
      body,
      synthesized_etag,
    } => {
      assert_eq!(body.as_ref(), b"hello world");
      assert_eq!(synthesized_etag, Some(synthesize_etag(b"hello world")));
    }
    _ => panic!("expected Memory"),
  }

  // Larger payload spills from RAM to disk seamlessly.
  let mut big = CacheTeeWriter::auto(8, &root, 1024, true);
  big.write_chunk(b"12345").await;
  big.write_chunk(b"67890abcdef").await;
  match big.finish().await {
    TeeFinished::Disk {
      tmp_path,
      body_len,
      synthesized_etag,
    } => {
      assert_eq!(body_len, 16);
      assert_eq!(std::fs::read(&tmp_path).unwrap(), b"1234567890abcdef");
      assert_eq!(synthesized_etag, Some(synthesize_etag(b"1234567890abcdef")));
      let _ = std::fs::remove_file(&tmp_path);
    }
    _ => panic!("expected Disk spill"),
  }

  let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn dropping_unfinished_disk_tee_removes_temp_part_file() {
  let root = tmp_root("drop");
  {
    let mut tee = CacheTeeWriter::disk(&root, 1024, false).await;
    tee.write_chunk(b"partial-bytes").await;
    // Dropped without finish().
  }
  let remaining: Vec<_> = std::fs::read_dir(root.join("tmp"))
    .unwrap()
    .flatten()
    .collect();
  assert!(
    remaining.is_empty(),
    "unfinished .part file must be cleaned"
  );
  let _ = std::fs::remove_dir_all(&root);
}
