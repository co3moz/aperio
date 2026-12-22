//! What this pins down: a slice rule in front of an origin that knows nothing
//! of `Range`. The visitor gets the range they asked for on the first request,
//! the file is stored even when they leave, one download at a time does that
//! for everybody, and one that stalls or outlives its use is given up.

use super::super::tests::slice_fixture;
use super::*;
use crate::state::PendingRequest;
use http_body_util::BodyExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Semaphore;

const CHUNK: usize = 1_000;
const CHUNKS: usize = 200;

fn file() -> Vec<u8> {
  (0..CHUNK * CHUNKS).map(|i| (i % 251) as u8).collect()
}

/// An origin that streams all of [`file`] whatever it is asked for, one chunk
/// per permit, so a test decides how far a download has got.
struct Origin {
  asked: Arc<AtomicUsize>,
  /// Bodies nobody reads any more.
  hung_up: Arc<AtomicUsize>,
  permits: Arc<Semaphore>,
}

impl Origin {
  fn send_all(&self) {
    self.permits.add_permits(100_000);
  }

  fn asked(&self) -> usize {
    self.asked.load(Ordering::SeqCst)
  }
}

struct Fixture {
  dir: std::path::PathBuf,
  state: Arc<AppState>,
  selected: SelectedClient,
  ctx: ResolvedRequestCache,
  origin: Origin,
}

impl Fixture {
  async fn new(label: &str, lock_timeout: Duration, idle: Duration) -> Fixture {
    let (dir, state, selected, mut ctx, mut requests) =
      slice_fixture(&format!("whole-{label}"), |cfg| {
        cfg.cache_lock_timeout = lock_timeout;
        cfg.gateway_response_timeout = idle;
      })
      .await;
    ctx.range = Some(serde_json::from_str("\"slice\"").unwrap());
    let origin = Origin {
      asked: Arc::default(),
      hung_up: Arc::default(),
      permits: Arc::new(Semaphore::new(0)),
    };
    let (asked, hung_up, permits) = (
      origin.asked.clone(),
      origin.hung_up.clone(),
      origin.permits.clone(),
    );
    let st = state.clone();
    tokio::spawn(async move {
      while let Some(Message::Text(text)) = requests.recv().await {
        let Ok(TunnelMessage::Request { id, .. }) = serde_json::from_str(&text) else {
          continue;
        };
        asked.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let (permits, hung_up) = (permits.clone(), hung_up.clone());
        tokio::spawn(async move {
          for chunk in file().chunks(CHUNK) {
            permits.acquire().await.unwrap().forget();
            let bytes = axum::body::Bytes::copy_from_slice(chunk);
            if tx.send(Ok(BodyFrame::Data(bytes))).await.is_err() {
              hung_up.fetch_add(1, Ordering::SeqCst);
              return;
            }
          }
        });
        let pending: Option<PendingRequest> = st.pending_requests.lock().await.remove(&id);
        let _ = pending.unwrap().tx.send(TunnelResponse {
          status: 200,
          headers: [
            ("content-type", "application/octet-stream".to_string()),
            ("content-length", (CHUNK * CHUNKS).to_string()),
            ("cache-control", "public, max-age=300".to_string()),
            ("etag", "\"pack\"".to_string()),
            ("accept-ranges", "none".to_string()),
          ]
          .map(|(k, v)| (k.to_string(), v))
          .to_vec(),
          body: None,
          body_raw: None,
          trailers: None,
          stream_rx: Some(rx),
          timings: None,
        });
      }
    });
    Fixture {
      dir,
      state,
      selected,
      ctx,
      origin,
    }
  }

  async fn get(&self, range: Option<&'static str>) -> SliceOutcome {
    let mut headers = HeaderMap::new();
    if let Some(range) = range {
      headers.insert("range", HeaderValue::from_static(range));
    }
    try_serve_sliced(
      &self.state,
      &self.selected,
      &self.ctx,
      4 * 1024 * 1024,
      &headers,
      "GET",
      "/video.bin",
      "/video.bin",
      Some("blobs.example.com"),
      None,
      Instant::now(),
    )
    .await
  }

  async fn served(&self, range: Option<&'static str>) -> Response {
    match self.get(range).await {
      SliceOutcome::Served(resp) => resp,
      SliceOutcome::Fallback => panic!("expected an answer from the origin"),
    }
  }

  fn storing(&self) -> bool {
    !self.state.cache_inflight.lock().unwrap().is_empty()
  }

  async fn stored(&self) -> Option<Vec<u8>> {
    let lookup = self.state.response_cache.lock().await.lookup_tiered(
      &self.ctx.cache_key,
      self.ctx.storage,
      Duration::ZERO,
      Duration::from_secs(3600),
      true,
    );
    let crate::cache::TieredLookup::Fresh(hit) = lookup else {
      return None;
    };
    let (_, _, resp) = cache_hit_response_with(hit, &HeaderMap::new(), false, None);
    Some(
      resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec(),
    )
  }

  fn unfinished_files(&self) -> usize {
    std::fs::read_dir(self.dir.join("tmp")).map_or(0, |d| d.count())
  }
}

impl Drop for Fixture {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.dir);
  }
}

/// Waits for `what`, which some other task is about to make true.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
  for _ in 0..500 {
    if done() {
      return;
    }
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
  panic!("never happened: {what}");
}

const LONG: Duration = Duration::from_secs(20);

#[tokio::test]
async fn the_first_range_is_cut_from_the_whole_file_and_the_file_is_stored() {
  let f = Fixture::new("cut", LONG, LONG).await;
  f.origin.send_all();
  let resp = f.served(Some("bytes=2500-4499")).await;
  assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
  let header = |name: &str| resp.headers().get(name).unwrap().to_str().unwrap();
  assert_eq!(header("content-range"), "bytes 2500-4499/200000");
  assert_eq!(header("content-length"), "2000");
  assert_eq!(header("x-aperio-cache"), "miss");
  // The origin said `none`. It is not the one cutting.
  assert_eq!(resp.headers().get_all("accept-ranges").iter().count(), 1);
  assert_eq!(header("accept-ranges"), "bytes");
  let body = resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(body.as_ref(), &file()[2_500..4_500]);

  until("the download ends", || !f.storing()).await;
  assert_eq!(f.stored().await, Some(file()));
  assert!(matches!(
    f.get(Some("bytes=0-9")).await,
    SliceOutcome::Fallback
  ));
  assert_eq!(f.origin.asked(), 1);
}

#[tokio::test]
async fn a_whole_request_gets_the_whole_file() {
  let f = Fixture::new("full", LONG, LONG).await;
  f.origin.send_all();
  let resp = f.served(None).await;
  assert_eq!(resp.status(), StatusCode::OK);
  assert_eq!(resp.headers().get("content-length").unwrap(), "200000");
  let body = resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(body.as_ref(), file());
  assert_eq!(f.stored().await, Some(file()));
}

/// `curl -i` on a binary file, or a player closing the game: the headers, a
/// little of the body, and gone.
#[tokio::test]
async fn a_visitor_who_leaves_does_not_stop_the_file_being_stored() {
  let f = Fixture::new("leaves", LONG, LONG).await;
  f.origin.permits.add_permits(3);
  let mut body = f.served(None).await.into_body();
  body.frame().await.unwrap().unwrap();
  drop(body);
  f.origin.send_all();
  until("the download ends", || !f.storing()).await;
  assert_eq!(f.stored().await, Some(file()));
  assert_eq!(f.origin.hung_up.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_request_during_the_download_waits_for_it_instead_of_starting_another() {
  let f = Fixture::new("waits", LONG, LONG).await;
  f.origin.permits.add_permits(3);
  drop(f.served(None).await);
  let (second, ()) = tokio::join!(f.get(Some("bytes=0-9")), async {
    tokio::time::sleep(Duration::from_millis(50)).await;
    f.origin.send_all();
  });
  // Left to the full-object path, which finds the file.
  assert!(matches!(second, SliceOutcome::Fallback));
  assert_eq!(f.stored().await, Some(file()));
  assert_eq!(f.origin.asked(), 1);
}

/// Past `cache.lock_timeout` a visitor is not kept waiting, but their own
/// download serves them alone: it is not stored, and it ends with them.
#[tokio::test]
async fn a_request_that_cannot_wait_takes_only_its_own_bytes() {
  let f = Fixture::new("impatient", Duration::from_millis(20), LONG).await;
  drop(f.served(None).await);
  assert!(f.storing());
  let resp = f.served(Some("bytes=1000-1999")).await;
  assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
  f.origin.send_all();
  let body = resp.into_body().collect().await.unwrap().to_bytes();
  assert_eq!(body.as_ref(), &file()[1_000..2_000]);
  until("its download ends once it is served", || {
    f.origin.hung_up.load(Ordering::SeqCst) == 1
  })
  .await;
  until("the first one goes on", || !f.storing()).await;
  assert_eq!(f.stored().await, Some(file()));
  assert_eq!(f.origin.asked(), 2);
}

#[tokio::test]
async fn an_origin_that_goes_quiet_after_the_visitor_left_is_given_up() {
  let f = Fixture::new("quiet", LONG, Duration::from_millis(200)).await;
  f.origin.permits.add_permits(3);
  let mut body = f.served(None).await.into_body();
  for _ in 0..3 {
    body.frame().await.unwrap().unwrap();
  }
  // It is quiet by now, so no chunk comes along to notice the visitor by.
  drop(body);
  until("the download is given up", || !f.storing()).await;
  assert_eq!(f.stored().await, None);
  until("its file is gone", || f.unfinished_files() == 0).await;
}

#[tokio::test]
async fn a_range_past_the_end_is_refused_with_the_size() {
  let f = Fixture::new("past", LONG, LONG).await;
  let resp = f.served(Some("bytes=200000-")).await;
  assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
  assert_eq!(
    resp.headers().get("content-range").unwrap(),
    "bytes */200000"
  );
  assert!(!f.storing());
}

#[test]
fn a_chunk_is_cut_to_the_part_of_it_that_was_asked_for() {
  let chunk = axum::body::Bytes::from_static(b"0123456789");
  let cut = |offset, range| cut_chunk(&chunk, offset, range);
  assert_eq!(cut(100, None), "0123456789");
  assert_eq!(cut(100, Some((103, 105))), "345");
  assert_eq!(cut(100, Some((90, 101))), "01");
  assert_eq!(cut(100, Some((108, 500))), "89");
  assert_eq!(cut(100, Some((0, 99))), "");
  assert_eq!(cut(100, Some((110, 120))), "");
}
