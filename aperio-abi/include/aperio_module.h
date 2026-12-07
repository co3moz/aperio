/*
 * Aperio Module C-ABI Header (ABI v1)
 *
 * Allows writing Aperio server dynamic modules (.so / .dll / .dylib) in
 * C, C++, Go (cgo -buildmode=c-shared), Zig, or Rust without relying on
 * Rust's unstable ABI.
 */
#ifndef APERIO_MODULE_H
#define APERIO_MODULE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define APERIO_ABI_VERSION 1u

#define APERIO_OK               0
#define APERIO_ERR             -1
#define APERIO_ERR_PANIC       -2
#define APERIO_ERR_NOT_FOUND   -3
#define APERIO_ERR_FORBIDDEN   -4
#define APERIO_ERR_BAD_REQUEST -5
#define APERIO_ERR_UNAVAILABLE -6

#define APERIO_LOG_ERROR 0u
#define APERIO_LOG_WARN  1u
#define APERIO_LOG_INFO  2u
#define APERIO_LOG_DEBUG 3u

#define APERIO_CAP_SETTINGS        (1ULL << 0)
#define APERIO_CAP_REQUEST_PRE     (1ULL << 1)
#define APERIO_CAP_REQUEST_POST    (1ULL << 2)
#define APERIO_CAP_CLIENT_DECLARE  (1ULL << 3)
#define APERIO_CAP_TUNNEL_MSG      (1ULL << 4)
#define APERIO_CAP_EVENTS          (1ULL << 5)
#define APERIO_CAP_TICK            (1ULL << 6)
#define APERIO_CAP_HTTP_API        (1ULL << 7)
#define APERIO_CAP_UI              (1ULL << 8)
#define APERIO_CAP_EXPLAIN         (1ULL << 9)
#define APERIO_CAP_FRAME_CODEC     (1ULL << 10)
#define APERIO_CAP_CERT_RESOLVER   (1ULL << 11)
#define APERIO_CAP_RESPONSE_STREAM (1ULL << 12)

typedef struct {
  const uint8_t *ptr;
  size_t len;
} AperioSlice;

typedef void (*AperioFreeFn)(uint8_t *ptr, size_t len, size_t cap);

typedef struct {
  uint8_t *ptr;
  size_t len;
  size_t cap;
  AperioFreeFn free;
} AperioOwnedBuf;

typedef struct {
  int32_t code;
  AperioOwnedBuf payload;
} AperioResult;

typedef void (*AperioReplyFn)(void *ctx, AperioResult result);

typedef struct {
  uint32_t abi_version;
  const void *host_ctx;
  void (*log)(const void *host, uint8_t level, AperioSlice target, AperioSlice msg);
  AperioResult (*kv_get)(const void *host, AperioSlice ns, AperioSlice key);
  int32_t (*kv_put)(const void *host, AperioSlice ns, AperioSlice key, AperioSlice val);
  int32_t (*kv_delete)(const void *host, AperioSlice ns, AperioSlice key);
  AperioResult (*kv_list)(const void *host, AperioSlice ns, AperioSlice prefix, uint32_t limit);
  void (*emit_event)(const void *host, AperioSlice org, AperioSlice name, AperioSlice data_json);
  void (*audit_log)(const void *host, AperioSlice org, AperioSlice action, AperioSlice actor, AperioSlice ip, AperioSlice detail);
  AperioResult (*read_metrics)(const void *host);
  void (*dispatch_request)(const void *host, AperioSlice org, AperioSlice req_json, AperioReplyFn reply_cb, void *reply_ctx);
} AperioHostApi;

typedef struct {
  uint32_t abi_version;
  AperioSlice id;
  AperioSlice version;
  uint64_t capabilities;
  int32_t priority;
  void *(*create)(const AperioHostApi *host);
  void (*destroy)(void *instance);
  AperioResult (*manifest)(void *instance);
  AperioResult (*on_settings)(void *instance, AperioSlice json);
  AperioResult (*on_request_pre)(void *instance, AperioSlice req_json);
  void (*on_request_post)(void *instance, AperioSlice tx_json);
  AperioResult (*on_client_declare)(void *instance, AperioSlice decl_json);
  int32_t (*on_tunnel_msg)(void *instance, AperioSlice client_id, AperioSlice msg_json);
  void (*on_event)(void *instance, AperioSlice event_json);
  void (*on_tick)(void *instance, uint64_t now_unix_ms);
  AperioResult (*on_explain)(void *instance, AperioSlice input_json);
  void (*handle_api)(void *instance, AperioSlice req_json, AperioReplyFn reply_cb, void *reply_ctx);
  AperioResult (*serve_ui_asset)(void *instance, AperioSlice path);
  AperioResult (*codec_encode)(void *instance, AperioSlice input);
  AperioResult (*codec_decode)(void *instance, AperioSlice input, size_t max_out);
} AperioModuleDescriptor;

/* Every dynamic module exports this single entrypoint symbol. */
const AperioModuleDescriptor *aperio_module_entry(void);

#ifdef __cplusplus
}
#endif

#endif /* APERIO_MODULE_H */
