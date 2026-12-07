//! Unit tests for `aperio-mod-compression`.

use super::*;

#[test]
fn zlib_round_trip_and_bomb_limit() {
  let host = Host::from_raw(std::ptr::null());
  let m = CompressionModule::new(host);
  let payload = b"aperio modular frame payload ".repeat(64);
  let compressed = m.codec_encode(&payload).expect("compressible payload");
  assert!(compressed.len() < payload.len());
  let restored = m.codec_decode(&compressed, payload.len() + 16).unwrap();
  assert_eq!(restored, payload);

  // Decompression ceiling guards against zip bombs.
  let err = m.codec_decode(&compressed, 32).unwrap_err();
  assert!(err.contains("exceeds"));
}
