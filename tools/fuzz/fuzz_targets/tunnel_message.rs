#![no_main]
//! Fuzzes the two JSON/zlib decode paths a peer feeds untrusted bytes into:
//! the `compression` module's `inflate` (zlib-inflate a compressed JSON
//! frame, output-bounded; the server has no codec of its own) and
//! `TunnelMessage` JSON deserialization. Neither may panic on arbitrary
//! input, and inflation must stay within the output cap.

use libfuzzer_sys::fuzz_target;

#[path = "../../../aperio-server/src/protocol.rs"]
mod protocol;

const MAX_OUT: usize = 1 << 20; // 1 MiB inflate cap, as the server uses.

fuzz_target!(|data: &[u8]| {
    // zlib frame decode: must not panic, and any output respects the cap.
    if let Ok(inflated) = aperio_mod_compression::inflate(data, MAX_OUT) {
        assert!(inflated.len() <= MAX_OUT, "inflate exceeded the output cap");
        // The inflated bytes are then parsed as a tunnel message.
        let _ = serde_json::from_slice::<protocol::TunnelMessage>(&inflated);
    }
    // Direct JSON decode of the raw bytes (uncompressed frame path).
    let _ = serde_json::from_slice::<protocol::TunnelMessage>(data);
});
