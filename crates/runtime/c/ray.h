/* Rayline runtime: shared declarations.
 * Every value is one 64-bit slot. Heap objects start with a reference count;
 * a negative count marks an immortal object (static literals). */
#ifndef RAY_H
#define RAY_H
#include <setjmp.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <stddef.h>
#include <sys/types.h>

typedef int64_t Val;

enum { K_UNIT, K_INTEGER, K_DECIMAL, K_FLOAT, K_BOOLEAN, K_TEXT, K_LIST, K_MAP, K_OPTIONAL, K_RECORD, K_UNION, K_FUNCTION, K_BYTES, K_HANDLE };
/* A function value is a record: [code, capture descriptor, captures...]. */

typedef struct RayType RayType;
/* `fill` makes the value of a field with a default, for a reader that does not
 * find it; null without one. */
typedef struct { const char *name; const RayType *type; int64_t (*fill)(void); } RayField;
typedef struct { const char *name; int64_t count; const RayField *fields; } RayVariant;
/* a: item, key or inner type; b: map value. Records have one variant. */
struct RayType {
    int64_t kind;
    const char *name;
    const RayType *a;
    const RayType *b;
    int64_t count;
    const RayVariant *variants;
    /* The `where` of a refined type; null otherwise. */
    int64_t (*valid)(Val);
};

/* The `cursor` of an empty text that holds a function after its bytes, for
 * `http.stream`; forgetting the text releases it. */
#define RAY_PARKED INT64_MAX

/* `len` counts bytes. `characters` is -1 until asked for; `cursor` remembers a
 * place of a text that is not ASCII, as `character << 32 | byte`; in a long one
 * it is instead the negated address of an index of byte positions. `Bytes` have
 * the same layout and use neither. */
typedef struct { int64_t rc; int64_t len; int64_t characters; int64_t cursor; char data[]; } Text;

/* The `cursor` of `Bytes` that show part of another buffer: `data` holds the
 * address instead of the bytes. Only `parallelChunks` makes them, so every
 * read of `Bytes` goes through `ray_data`. */
#define RAY_VIEW (INT64_MAX - 1)
static inline char *ray_data(const Text *t) {
    char *at = (char *)t->data;
    if (__builtin_expect(t->cursor == RAY_VIEW, 0)) memcpy(&at, t->data, sizeof at);
    return at;
}

/* task.c: a view becomes ordinary `Bytes`, with its own copy. */
void ray_chunk_keep(void);
void ray_chunk_gone(const Text *t);
typedef struct { int64_t rc; int64_t len; int64_t cap; Val *items; } List;
typedef struct {
    int64_t rc; int64_t len; int64_t cap;
    Val *keys; Val *values;
    int64_t buckets; int32_t *index; /* open addressing, entry + 1 */
    const RayType *key;
    /* Entries in order, `len` live ones among the first `used` slots. */
    int64_t used;
    unsigned char *gone;
    int64_t recent; /* the entry found last: a hint, checked before use */
} Map;

static inline bool ray_entry(const Map *m, int64_t slot) { return !m->gone || !m->gone[slot]; }
typedef struct { int64_t rc; Val fields[]; } Record;
typedef struct { int64_t rc; int64_t tag; Val fields[]; } Union;
typedef struct { int64_t rc; Val value; } Box;
/* `Decimal`: its 128 bits in two halves (decimal.c). */
typedef struct { int64_t rc; uint64_t low; int64_t high; } Decimal;
/* A resource: `close` runs when the last reference goes. */
typedef struct Handle { int64_t rc; void (*close)(struct Handle *); int64_t descriptor; } Handle;

#define PTR(type, v) ((type *)(intptr_t)(v))
#define VAL(p) ((Val)(intptr_t)(p))

/* shared.c and network.c: closes `handle` if it is a `network.Descriptor`. */
bool ray_descriptor_close(Val handle);
int ray_network_unix(Val connection, bool reading, const char **why);

/* memory.c */
extern bool ray_threaded;
void ray_start_threads(void);
void *ray_alloc(size_t size);
void *ray_realloc(void *p, size_t size);
void ray_free(void *p);
void ray_retain(Val v);
void ray_release(Val v, const RayType *t);
/* Whether a value read from outside holds the `where` of its type. */
bool ray_holds(Val v, const RayType *t);
void ray_unique(Val *slot, const RayType *t);
Val ray_box(Val v);
Val ray_record(int64_t fields);
void ray_leak_report(void);
bool ray_heap(const RayType *t);
/* A variant that only carries the value of an interface. */
#define RAY_WRAPS(variant) ((variant)->count == 1 && !(variant)->fields[0].name[0])
/* A union written in JSON as the value alone: an interface, or `json.Value`,
 * whose variant without fields comes first and is `null`. */
#define RAY_BARE(t) ((t)->count && RAY_WRAPS(&(t)->variants[(t)->count - 1]))
/* A union whose variants have no fields: JSON writes one as its name. */
static inline bool ray_names_only(const RayType *t) {
    for (int64_t i = 0; i < t->count; i++)
        if (t->variants[i].count) return false;
    return true;
}

/* text.c */
Val ray_text(const char *data, int64_t len);
Val ray_cstring(const char *s);
int64_t ray_text_compare(Val a, Val b);

/* list.c, map.c */
Val ray_list_new(int64_t capacity);
void ray_list_push(Val list, Val item);
Val ray_map_new(const RayType *key);
int64_t ray_map_find(Val map, Val key);
void ray_map_set(Val map, Val key, Val value, const RayType *t);

/* value.c */
int64_t ray_equals(Val a, Val b, const RayType *t);
int64_t ray_text_equals(Val a, Val b);
void ray_text_forget(Text *t);
Val ray_show(Val v, const RayType *t);

/* network.c */
int ray_dial(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error);
void *ray_tls_client(int socket, const char *name);
int ray_tls_read(void *session, void *to, int n);
int ray_tls_write(void *session, const void *from, int n);
int ray_tls_pending(void *session);
void ray_tls_close(void *session);

/* websocket.c */
void ray_websocket_run(int socket, void *tls, const char *early, size_t n, const char *key, Val handler);
void ray_websockets_stop(void);

/* buffer.c */
typedef struct { char *data; size_t len, cap; } Buffer;
void ray_buffer_add(Buffer *b, const char *s, size_t n);
void ray_buffer_str(Buffer *b, const char *s);
void ray_buffer_quoted(Buffer *b, const char *s, size_t n);
void ray_buffer_hex(Buffer *b, const char *s, size_t n);
#define RAY_SCALAR 64
size_t ray_format_scalar(char *out, Val v, int64_t kind);
void ray_buffer_scalar(Buffer *b, Val v, int64_t kind);
Val ray_buffer_text(Buffer *b);

/* report.c */
/* Where a panic of this thread goes back to, instead of ending the program. */
extern _Thread_local jmp_buf *ray_recovery;
/* A generated function frame: owned slots released if this thread panics. */
typedef struct RayFrame RayFrame;
extern _Thread_local RayFrame *ray_frames;
extern _Thread_local int ray_shielded;
void ray_unwind(RayFrame *until);
void ray_checkpoint(void);
void ray_frame_enter(RayFrame *frame, int64_t count, Val **slots, const RayType **types);
void ray_frame_leave(void);
_Noreturn void ray_panic(const char *message, const char *at);
/* Set `*error` to the `Error { message }` of a library, and return 0. */
Val ray_error(const char *message, Val *error);
/* The same for `http.Error { status, message }`, with no status. */
Val ray_status_error(const char *message, Val *error);
/* The substitutes of a test (substitute.c). */
void ray_substitutes_reset(void);
bool ray_http_faked(void);
bool ray_fake_reply(const char *method, const char *url, long *status, const char **body, size_t *body_len);
void ray_refuse_unfaked(const char *what);
bool ray_clock_faked(int64_t *now);
bool ray_clock_advance(int64_t milliseconds);
bool ray_random_faked(uint64_t *out);
bool ray_environment_faked(const char *name, const char **value);
void ray_confine_path(const char *path);
/* decimal.c */
__int128 ray_decimal_value(Val v);
Val ray_decimal(__int128 value);
Val ray_decimal_from_integer(int64_t v);
int64_t ray_decimal_compare(Val a, Val b);
bool ray_decimal_read(const char *s, size_t length, __int128 *out);
size_t ray_decimal_format(char *out, Val v);
/* Generated test values (sample.c). */
void ray_sample_begin(void);
void ray_sample_end(void);
const char *ray_sample_used(char *out, size_t room);
void ray_sample_small(int size, int attempt);
void ray_sample_restore(const char *described);
void ray_diagnose_footer(const char *line);
bool ray_test_failed(void);
/* What a failed test says (diagnose.c). */
void ray_diagnose_reset(void);
const char *ray_paint(const char *code);
const char *ray_diagnose_text(size_t *length);
Buffer ray_diagnose_take(void);
void ray_diagnose_put(Buffer kept);
void ray_test_remark(const char *text);
void ray_diagnose(const char *message, const char *path, int64_t line, int64_t column, int64_t length);
void ray_diagnose_panic(const char *message, const char *at);
void ray_test_mark_failed(void);
/* Set while a test can take a panic as a result. */
extern bool ray_panic_captured;
_Noreturn void ray_permission_denied(const char *permission, const char *what, const char *value, const char *at);

/* system.c */
Val ray_file_error(Val path, const char *message, Val *error);
/* The path to open after a permission check; `*held` is to be closed after. */
const char *ray_use_path(Val path, int *held, char *buffer, size_t size);
const char *ray_spawn(Val program, Val arguments, int input, int output, int errors, pid_t *pid);
/* stream.c: restores the terminal and kills the processes left. */
void ray_leave_system(void);
void ray_end_signal(int number);
void ray_guard_stack(void);
void ray_cost_enable(void);
void ray_cost_report(void);

/* bytes.c */
bool ray_utf8(const char *bytes, int64_t n);

/* task.c */
bool ray_cancelled(void);
extern int ray_running;

extern const RayType ray_type_text;
extern const RayType ray_type_integer;
#endif
