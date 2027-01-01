#ifndef VELA_H
#define VELA_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

/* All operations are synchronous and thread-affine. Zero is an invalid
 * token. Status functions return 1 on success, 0 on failure. Pointer inputs
 * must be valid for the call, including across reentry. Names and paths are
 * NUL-terminated UTF-8. Data spans may be NULL only for length zero. */
typedef uint64_t vela_engine, vela_context, vela_value;
typedef struct { const void *data; size_t len; } vela_span; /* bytes */
typedef vela_value (*vela_callback)(vela_context, const vela_value *, size_t, void *);
typedef double (*vela_binary)(double, double);

vela_engine vela_new(void);
int vela_close(vela_engine);
/* Last failure on this thread, valid until the next failure. */
const char *vela_error(void);
int vela_register_f64_2(vela_engine, const char *name, vela_binary);
/* module = "" for entry. writable is a list of formal names, NULL/0 by
 * default. Callback code and userdata remain host-owned until close. */
int vela_register(vela_engine, const char *module, const char *name, size_t arity,
                  const char *const *writable, size_t count, vela_callback, void *userdata);
int vela_limit(vela_engine, const char *name, size_t value);
int vela_load(vela_engine, const char *path); /* .vela or .vprog */
int vela_source(vela_engine, const char *text, size_t len);
int vela_script(vela_engine, uint8_t *exit_code);
int vela_svg(vela_engine);
int vela_scene(vela_engine);
int vela_frame(vela_engine, int64_t numerator, uint64_t denominator, uint32_t size[2]);
int vela_audio(vela_engine, double start, double duration, size_t event);
/* Borrow stdout, SVG, frame pixels or native Float32 event PCM until next
 * execution/load/close. Copy before reusing the engine. */
vela_span vela_output(vela_engine);

/* One persistent instance per engine. Loading or starting another program,
 * reset and close retire retained values. The registration snapshot is
 * fixed at start. No engine operations during a callback on that engine. */
int vela_start(vela_engine);
int vela_reset(vela_engine);
/* Nonzero cancels. NULL unsets the hook. Reset clears it. */
int vela_set_cancel(vela_engine, int (*poll)(void *), void *userdata);
vela_value vela_call(vela_engine, const char *name, const vela_value *, size_t, double time);
vela_value vela_apply(vela_engine, vela_value function, const vela_value *, size_t, double time);
vela_value vela_scope(vela_engine, vela_callback, void *userdata, double time);
int vela_release(vela_engine, vela_value);
int vela_read_number(vela_engine, vela_value, double *);
int vela_read_bool(vela_engine, vela_value, int *);
vela_span vela_read_string(vela_engine, vela_value); /* until release/reset/close */

/* Callback-local operations. Return one live token, or vela_fail(...).
 * First error fails the callback even if ignored. Arguments, new values,
 * context and spans expire on return. vela_retain produces an independent
 * owned token like call/apply/scope. Release once or let the instance end.
 * Single-run script and media tokens expire when that execution ends. */
enum vela_type {
    VELA_INVALID, VELA_UNDEFINED, VELA_NULL, VELA_BOOL, VELA_NUMBER,
    VELA_STRING, VELA_UNITS, VELA_ARRAY, VELA_OBJECT, VELA_COLLECTION,
    VELA_CURSOR, VELA_FUNCTION, VELA_NATIVE, VELA_FRAGMENT, VELA_IDENTITY,
    VELA_BYTES, VELA_TYPED, VELA_MATRIX, VELA_PATH2D, VELA_CURVE, VELA_WAVE
};
vela_value vela_fail(vela_context, const char *reason);
vela_value vela_retain(vela_context, vela_value);
int vela_kind(vela_context, vela_value);
int vela_same(vela_context, vela_value, vela_value); /* 1 equal, 0 different or failure */
vela_value vela_undefined(vela_context);
vela_value vela_null(vela_context);
vela_value vela_bool(vela_context, int);
vela_value vela_number(vela_context, double);
vela_value vela_string(vela_context, const char *, size_t);
int vela_as_number(vela_context, vela_value, double *);
int vela_as_bool(vela_context, vela_value, int *);
vela_span vela_as_string(vela_context, vela_value);
vela_value vela_object(vela_context);
vela_value vela_array(vela_context, const vela_value *, size_t);
vela_value vela_get(vela_context, vela_value, const char *key);
int vela_set(vela_context, vela_value, const char *key, vela_value);
vela_value vela_identity(vela_context, vela_value);
vela_value vela_inspect(vela_context, vela_value fragment, vela_value options);
vela_value vela_construct(vela_context, const char *name, const vela_value *, size_t);
vela_value vela_invoke(vela_context, vela_value function, const vela_value *, size_t);
vela_value vela_method(vela_context, vela_value receiver, const char *name, const vela_value *, size_t);

/* Copy-in and copy-out. Native endian. f,d,H,I = Float32,Float64,Uint16,Uint32.
 * Buffer slices count elements. B denotes bytes. Output spans are measured
 * in bytes. Use memcpy for potentially unaligned typed data. */
vela_value vela_typed(vela_context, char kind, const void *, size_t byte_len);
vela_value vela_bytes(vela_context, const void *, size_t byte_len);
/* Views alias immutable storage created with vela_bytes. Offsets in bytes,
 * lengths in elements. Views keep storage alive. Compare with vela_same
 * for value identity, vela_same_storage for backing allocation. */
vela_value vela_view(vela_context, vela_value storage, char kind, size_t byte_offset, size_t count);
int vela_view_info(vela_context, vela_value, char *kind, size_t *byte_offset, size_t *count);
int vela_same_storage(vela_context, vela_value, vela_value);
vela_span vela_buffer(vela_context, vela_value, size_t start, size_t count, char *kind);
vela_value vela_utf16(vela_context, const uint16_t *, size_t count);
vela_span vela_units(vela_context, vela_value);
vela_value vela_matrix(vela_context, const double *, size_t count);
vela_span vela_elements(vela_context, vela_value);
#ifdef __cplusplus
}
#endif
#endif
