//! Turning a resolved service into running connections: one task per
//! connection for a fixed `connections:`, and a supervisor that opens and
//! retires them for an elastic range.

use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{info, warn};

use crate::service::{
  Connection, ConnectionCeiling, Link, Members, Progress, Shared, Stop, run_service,
};

/// One running task and how to ask it to go.
pub(crate) type Running = (watch::Sender<Stop>, tokio::task::JoinHandle<()>);

/// What the connections of one service, or of one group that shares, are all
/// started from.
#[derive(Clone)]
pub(crate) struct Start {
  pub(crate) link: Link,
  pub(crate) members: watch::Receiver<Members>,
  pub(crate) shared: Shared,
  /// The first connection learns what the server permits and the rest size
  /// themselves from it, instead of each finding out by being closed.
  pub(crate) ceiling: ConnectionCeiling,
  pub(crate) progress: Arc<Progress>,
}

/// Starts the connections `start` asks for. A service with `connections: N`
/// runs as N parallel tunnel connections, and an elastic pool as a single
/// supervisor task that owns its own: that puts the decision to open or retire
/// a connection next to the state it is made from.
pub(crate) fn spawn_connections(start: &Start) -> Vec<Running> {
  if start.link.connections_min < start.link.connections {
    let (stop_tx, stop_rx) = watch::channel(Stop::No);
    let handle = tokio::spawn(run_elastic_pool(start.clone(), stop_rx));
    return vec![(stop_tx, handle)];
  }
  (1..=start.link.connections)
    .map(|index| spawn_connection(start, index))
    .collect()
}

/// Starts connection number `index`. The first keeps the client id and the
/// others derive `<id>-c2`, `<id>-c3`, ... so every connection has a distinct
/// instance id (no shared-id ambiguity for failover or `aperio-client bind`
/// lookups).
fn spawn_connection(start: &Start, index: u32) -> Running {
  let mut link = start.link.clone();
  if index > 1 {
    link.client_id = format!("{}-c{}", link.client_id, index);
  }
  let (stop_tx, stop_rx) = watch::channel(Stop::No);
  let handle = tokio::spawn(run_service(Connection {
    link,
    members: start.members.clone(),
    shared: start.shared.clone(),
    stop: stop_rx,
    index,
    ceiling: start.ceiling.clone(),
    progress: start.progress.clone(),
  }));
  (stop_tx, handle)
}

/// The number to give a pool's next connection: the lowest one not in use.
///
/// Not `len + 1`. Entries do not only leave a pool from the end, a connection
/// past the server's announced ceiling stands down by itself, so after one of
/// those the length and the highest number in use are different things and
/// counting from the length hands out a number a live connection is already
/// answering to. Two clients with one id is exactly the ambiguity the
/// per-connection suffix exists to prevent.
pub(crate) fn next_connection_number(taken: impl IntoIterator<Item = u32>) -> u32 {
  let taken: Vec<u32> = taken.into_iter().collect();
  (1..).find(|n| !taken.contains(n)).unwrap_or(1)
}

/// How often the elastic pool looks at its load.
const POOL_TICK: Duration = Duration::from_secs(2);
/// Requests in flight per connection above which the pool opens another one.
///
/// A tunnel connection multiplexes requests, so this is not a hard capacity,
/// it is the point at which a connection's frames start queueing behind each
/// other rather than going out as they arrive.
const POOL_GROW_PER_CONNECTION: usize = 8;
/// Load per connection below which the pool gives one back.
///
/// Deliberately well under the growth figure: the gap is the hysteresis that
/// stops a service sitting between the two thresholds from opening and closing
/// a connection every few seconds, which costs both ends more than the
/// connection ever saved.
const POOL_SHRINK_PER_CONNECTION: usize = 2;
/// Quiet period after growing before the pool may grow again. One connection
/// at a time, with a pause to see whether it helped.
const POOL_GROW_COOLDOWN: Duration = Duration::from_secs(10);
/// Quiet period before the pool gives a connection back. Much longer than the
/// growth cooldown on purpose: being one connection too many costs a little
/// memory, being one too few costs latency on live traffic, so the pool is
/// eager to grow and reluctant to shrink.
const POOL_SHRINK_COOLDOWN: Duration = Duration::from_secs(120);
/// How long the pool holds off growing after one of its connections stood
/// down. The usual cause is a server with no room for another (its tunnel
/// limit, or the organization's client quota), and asking again at the growth
/// pace would put a refused handshake and two warnings in the log every ten
/// seconds for as long as the load lasts.
const POOL_REFUSED_HOLD: Duration = Duration::from_secs(120);

/// Runs a service whose `connections:` is a range, opening `min` connections
/// and growing towards `max` while the pool is busy.
///
/// Growth is driven by requests in flight rather than by a request *rate*: a
/// thousand requests a second that all answer in a millisecond need one
/// connection, and ten slow uploads need room to run in parallel. In flight is
/// the quantity that tells those apart.
async fn run_elastic_pool(start: Start, mut stop_rx: watch::Receiver<Stop>) {
  let link = &start.link;
  // The service's counter, which every version of it on these connections
  // keeps.
  let Some(load) = start
    .members
    .borrow()
    .first()
    .map(|m| m.spec.pool_load.clone())
  else {
    return;
  };
  // The connection number is carried alongside the handle rather than implied
  // by the position, because entries do not only leave from the end: a
  // connection past the server's ceiling stands down on its own, and deriving
  // the next number from the length would then hand out a number a live
  // connection is already using.
  let mut pool: Vec<(u32, watch::Sender<Stop>, tokio::task::JoinHandle<()>)> = Vec::new();
  // Given back, and staying open for the streams still on them. Not part of
  // the pool's size, but their numbers are taken.
  let mut retiring: Vec<(u32, watch::Sender<Stop>, tokio::task::JoinHandle<()>)> = Vec::new();
  for conn in 1..=link.connections_min {
    let (stop_tx, handle) = spawn_connection(&start, conn);
    pool.push((conn, stop_tx, handle));
  }
  load.set_open(link.connections_min);
  info!(
    "[{}] Elastic pool: {} connection(s) open, growing to {} under load",
    link.client_id, link.connections_min, link.connections
  );
  let mut grew_at = tokio::time::Instant::now();
  let mut shrank_at = tokio::time::Instant::now();
  let mut grow_after = tokio::time::Instant::now();
  let mut ticker = tokio::time::interval(POOL_TICK);
  ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
  loop {
    tokio::select! {
      changed = stop_rx.changed() => {
        if changed.is_err() || *stop_rx.borrow() != Stop::No {
          break;
        }
      }
      _ = ticker.tick() => {
        // A connection whose task has ended is not open, whatever the pool
        // spawned. The server announces a per-service ceiling and a
        // connection above it stands down by returning, so a pool told to
        // start more than the server allows was counting connections that had
        // never opened: the dashboard and the Ping reported them, and the
        // growth arithmetic divided by them.
        let before = pool.len();
        pool.retain(|(_, _, handle)| !handle.is_finished());
        if pool.len() != before {
          grow_after = tokio::time::Instant::now() + POOL_REFUSED_HOLD;
          warn!(
            "[{}] {} connection(s) of this pool are not running (the server's \
             ceiling, or a connection that gave up); the pool is {} deep",
            link.client_id,
            before - pool.len(),
            pool.len()
          );
          load.set_open(pool.len() as u32);
        }
        retiring.retain(|(_, _, handle)| !handle.is_finished());
        let peak = load.take_peak();
        let open = pool.len() as u32;
        let now = tokio::time::Instant::now();
        // The server's announced ceiling wins over the file: asking for a
        // connection it will refuse just burns a handshake.
        let permitted = start
          .ceiling
          .permitted()
          .unwrap_or(link.connections)
          .min(link.connections);
        if open < permitted
          && peak >= open as usize * POOL_GROW_PER_CONNECTION
          && now.duration_since(grew_at) >= POOL_GROW_COOLDOWN
          && now >= grow_after
        {
          let conn = next_connection_number(pool.iter().chain(&retiring).map(|(c, _, _)| *c));
          info!(
            "[{}] {} request(s) in flight over {} connection(s); opening connection {}",
            link.client_id, peak, open, conn
          );
          let (stop_tx, handle) = spawn_connection(&start, conn);
          pool.push((conn, stop_tx, handle));
          load.set_open(pool.len() as u32);
          grew_at = now;
          shrank_at = now;
          continue;
        }
        if open > link.connections_min
          && peak <= (open as usize - 1) * POOL_SHRINK_PER_CONNECTION
          && now.duration_since(shrank_at) >= POOL_SHRINK_COOLDOWN
        {
          if let Some((conn, stop_tx, handle)) = pool.pop() {
            info!(
              "[{}] Load dropped to {} request(s) in flight over {} connection(s); \
               retiring connection {} (pool floor is {})",
              link.client_id, peak, open, conn, link.connections_min
            );
            // Not waited for: it closes when what is open on it has finished,
            // which for a WebSocket is when its visitor leaves. Its number
            // stays taken until then. Letting it overlap with a connection
            // that got the same one would put two clients with one id in
            // front of the server, which is exactly the ambiguity the
            // per-connection suffix exists to prevent.
            stop_tx.send_replace(Stop::Finish);
            retiring.push((conn, stop_tx, handle));
            load.set_open(pool.len() as u32);
          }
          shrank_at = tokio::time::Instant::now();
          grew_at = shrank_at;
        }
      }
    }
  }
  pool.append(&mut retiring);
  // Every connection goes the way the pool was asked to, and is told again
  // when the supervisor changes its mind about how.
  loop {
    pool.retain(|(_, _, handle)| !handle.is_finished());
    if pool.is_empty() {
      return;
    }
    let stop = match *stop_rx.borrow_and_update() {
      Stop::No => Stop::Finish,
      asked => asked,
    };
    for (_, stop_tx, _) in &pool {
      stop_tx.send_if_modified(|current| {
        // One already finishing is past being asked to wait for a quiet
        // moment.
        let changes = *current != stop && *current != Stop::Finish;
        if changes {
          *current = stop;
        }
        changes
      });
    }
    let all_gone = futures_util::future::join_all(pool.iter_mut().map(|(_, _, handle)| handle));
    tokio::select! {
      _ = all_gone => return,
      changed = stop_rx.changed() => {
        if changed.is_err() {
          // Nobody is left to say anything more.
          for (_, _, handle) in pool.iter_mut().filter(|(_, _, h)| !h.is_finished()) {
            let _ = handle.await;
          }
          return;
        }
      }
    }
  }
}
