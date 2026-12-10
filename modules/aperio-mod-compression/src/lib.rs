//! Official Aperio dynamic module: `compression` (optional zlib tunnel frame
//! codec, keeping `flate2` outside the Base server binary).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};

use aperio_sdk::prelude::*;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(default)]
struct CompressionSettings {
  /// Zlib compression level (1 = fast, 6 = default, 9 = best).
  level: u32,
}

impl Default for CompressionSettings {
  fn default() -> Self {
    Self { level: 1 }
  }
}

pub struct CompressionModule {
  _host: Host,
  level: AtomicU32,
}

impl AperioPlugin for CompressionModule {
  const ID: &'static str = "compression";
  const VERSION: &'static str = env!("CARGO_PKG_VERSION");
  const CAPABILITIES: u64 = CAP_SETTINGS | CAP_FRAME_CODEC;

  fn new(host: Host) -> Self {
    Self {
      _host: host,
      level: AtomicU32::new(1),
    }
  }

  fn manifest(&self) -> Manifest {
    Manifest {
      id: Self::ID.to_string(),
      version: Self::VERSION.to_string(),
      description: "Optional zlib tunnel frame compression codec".to_string(),
      requires: Vec::new(),
      settings_schema: Some(serde_json::json!({
        "type": "object",
        "properties": {
          "level": {
            "type": "integer",
            "minimum": 1,
            "maximum": 9,
            "default": 1,
            "description": "Zlib compression level (1 = fast, 9 = smallest)"
          }
        }
      })),
      ui: None,
      ui_slots: Vec::new(),
      routes: Vec::new(),
      i18n: Default::default(),
    }
  }

  fn on_settings(&self, settings: ModuleSettings) -> Result<(), String> {
    let value = settings.config;
    if value.is_null() {
      return Ok(());
    }
    let parsed: CompressionSettings =
      serde_json::from_value(value).map_err(|e| format!("invalid compression settings: {e}"))?;
    self
      .level
      .store(parsed.level.clamp(1, 9), Ordering::Relaxed);
    Ok(())
  }

  fn codec_encode(&self, input: &[u8]) -> Option<Vec<u8>> {
    let level = Compression::new(self.level.load(Ordering::Relaxed));
    let mut enc = ZlibEncoder::new(Vec::new(), level);
    enc.write_all(input).ok()?;
    let out = enc.finish().ok()?;
    (out.len() < input.len()).then_some(out)
  }

  fn codec_decode(&self, input: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
    inflate(input, max_out)
  }
}

/// Inflates a zlib frame a peer sent, reading at most one byte past
/// `max_out`, so a decompression bomb costs the limit and no more.
///
/// Public because it is the one decoder of untrusted tunnel bytes this
/// module owns, and the protocol fuzzer (`tools/fuzz`) runs it directly.
pub fn inflate(input: &[u8], max_out: usize) -> Result<Vec<u8>, String> {
  let mut out = Vec::new();
  let mut dec = ZlibDecoder::new(input).take(max_out as u64 + 1);
  dec
    .read_to_end(&mut out)
    .map_err(|e| format!("zlib inflate failed: {e}"))?;
  if out.len() > max_out {
    return Err(format!("decompressed payload exceeds {max_out} byte limit"));
  }
  Ok(out)
}

aperio_export_module!(CompressionModule);

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
