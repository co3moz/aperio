//! What has to be true before a connection is allowed to dial for the first
//! time: whatever its services depend on is up, their startup delay has
//! passed, and the server's announced ceiling leaves room for it.
//!
//! All of them run once per connection and never again, which is why they are
//! here rather than in the reconnect loop: a reconnect is the same connection
//! coming back, not a new one asking permission. A service that joins a
//! connection later goes through none of them, so the supervisor does not let
//! one that asked for a delay or an order of its own join.

use super::*;

/// Runs the gates in order. `false` means this connection should not open at
/// all, and the reason has already been logged.
pub(crate) async fn prepare(
  members: &[Arc<Member>],
  shared: &Shared,
  connection_index: u32,
  ceiling: &ConnectionCeiling,
) -> bool {
  // A connection with nothing to serve is not a connection.
  if members.is_empty() {
    error!("Refusing to open a connection: it was given no services to serve");
    return false;
  }
  let label = label_of(members.iter().map(|m| &m.spec));

  // Lifecycle gates, before anything is dialed. Only the first connection of a
  // pool waits: the others are the same service, and making each of them sit
  // through the same delay would turn a five-second stagger into a
  // five-second-per-connection one.
  //
  // A multiplexed connection waits for every one of its services: they are
  // opening one socket together, so the last one that is ready is when it can
  // open. The waits run in sequence and the delays do not add up in a way that
  // matters, `depends_on` is a shared grace period rather than a per-service
  // one, and `startup_delay` is taken as the longest rather than the sum.
  if connection_index == 1 {
    let depends_on: Vec<String> = {
      let mut all: Vec<String> = members
        .iter()
        .flat_map(|m| m.spec.depends_on.clone())
        .collect();
      // A service of this connection cannot wait for a service of this
      // connection: nothing would ever come up. Dropped rather than refused,
      // because the file is not wrong, it is describing an order that
      // multiplexing has made moot by putting both on one socket.
      all.retain(|d| {
        !members
          .iter()
          .any(|m| m.spec.name.as_deref() == Some(d.as_str()))
      });
      all.sort();
      all.dedup();
      all
    };
    let startup_delay = members
      .iter()
      .map(|m| m.spec.startup_delay)
      .max()
      .unwrap_or(0);
    if !depends_on.is_empty() {
      let missing = await_dependencies(shared, &depends_on).await;
      if !missing.is_empty() {
        warn!(
          "[{}] depends_on: {} did not come up within {}s; starting anyway",
          label,
          missing.join(", "),
          DEPENDS_ON_GRACE.as_secs()
        );
      }
    }
    if startup_delay > 0 {
      info!(
        "[{}] startup_delay: waiting {}s before opening the tunnel",
        label, startup_delay
      );
      tokio::time::sleep(Duration::from_secs(startup_delay)).await;
    }
  }

  // Connections beyond the first wait for the server's announced ceiling
  // before opening a socket. Five seconds is the whole budget: past that the
  // server is either old (no announcement) or slow, and in both cases trying
  // is better than a connection that never happens.
  if connection_index > 1
    && let Some(permitted) = ceiling.learned(Duration::from_secs(5)).await
    && connection_index > permitted
  {
    warn!(
      "[{}] The server permits {} parallel connection(s) for this service; \
     connection {} stands down. Raise limits.connections_per_service on the server \
     (or the token's max_connections) to use more.",
      label, permitted, connection_index
    );
    return false;
  }
  true
}
