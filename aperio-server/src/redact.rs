//! Secret redaction for the request inspector.
//!
//! Captured requests keep their raw form in memory (replay must re-send the
//! original bytes), but everything served to the dashboard passes through
//! here first: credential-bearing headers and secret-looking body fields are
//! masked so tokens and passwords never reach a viewer's browser, the HAR
//! download, or copy-as-cURL. Disable with `inspector.redact: false`. The
//! masking itself is `aperio_config::redact`, shared with the `inbox` module.

use crate::state::CapturedRequest;
pub(crate) use aperio_config::redact::*;

/// Whether the inspector masks secrets (`inspector.redact`), read per call
/// so a settings change applies to the next capture shown.
pub(crate) fn redaction_enabled() -> bool {
  crate::live::current().inspector.redact
}

/// The dashboard-facing view of a captured request: same shape, secrets
/// masked. The in-memory original stays intact so replay re-sends the real
/// bytes.
pub(crate) fn redacted_view(captured: &CapturedRequest) -> CapturedRequest {
  if !redaction_enabled() {
    return captured.clone();
  }
  let mut view = captured.clone();
  view.uri = redact_uri(&view.uri);
  view.req_headers = redact_headers(&view.req_headers);
  view.resp_headers = redact_headers(&view.resp_headers);
  view.req_body = view.req_body.as_deref().map(redact_body_b64);
  view.resp_body = view.resp_body.as_deref().map(redact_body_b64);
  view
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
