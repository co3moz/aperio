//! Tests pinning down C-ABI buffer ownership, round-trips, and slice safety.

use super::*;

#[test]
fn owned_buf_round_trip_string() {
  let buf = AperioOwnedBuf::from_string("hello aperio".to_string());
  assert_eq!(buf.as_bytes(), b"hello aperio");
  let local = buf.into_local_string().expect("valid utf-8");
  assert_eq!(local, "hello aperio");
}

#[test]
fn empty_buffers_and_slices_are_safe() {
  let s = AperioSlice::empty();
  assert_eq!(unsafe { s.as_bytes() }, &[]);
  assert_eq!(unsafe { s.as_str() }.unwrap(), "");

  let buf = AperioOwnedBuf::empty();
  assert_eq!(buf.as_bytes(), &[]);
  assert!(buf.into_local_vec().is_empty());
}

#[test]
fn result_helpers_encode_status_and_payload() {
  let ok = AperioResult::ok_string("{\"ok\":true}".to_string());
  assert!(ok.is_ok());
  assert_eq!(ok.payload.into_local_string().unwrap(), "{\"ok\":true}");

  let err = AperioResult::err(APERIO_ERR_BAD_REQUEST, "invalid setting");
  assert!(!err.is_ok());
  assert_eq!(err.code, APERIO_ERR_BAD_REQUEST);
  assert_eq!(err.payload.into_local_string().unwrap(), "invalid setting");
}
