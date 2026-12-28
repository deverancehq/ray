/* Roseline runtime: shared declarations.
 * Every value is one 64-bit slot. Heap objects start with a reference count;
 * a negative count marks an immortal object (static literals). */
#ifndef ROSE_H
#define ROSE_H
#include <setjmp.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

typedef int64_t Val;

enum { K_UNIT, K_INTEGER, K_DECIMAL, K_FLOAT, K_BOOLEAN, K_TEXT, K_LIST, K_MAP, K_OPTIONAL, K_RECORD, K_UNION, K_FUNCTION, K_BYTES, K_HANDLE };
/* A function value is a record: [code, capture descriptor, captures...]. */

typedef struct RoseType RoseType;
/* `fill` makes the value of a field with a default, for a reader that does not
 * find it; null without one. */
typedef struct { const char *name; const RoseType *type; int64_t (*fill)(void); } RoseField;
typedef struct { const char *name; int64_t count; const RoseField *fields; } RoseVariant;
/* a: item, key or inner type; b: map value. Records have one variant. */
struct RoseType {
    int64_t kind;
    const char *name;
    const RoseType *a;
    const RoseType *b;
    int64_t count;
    const RoseVariant *variants;
};

/* `len` counts bytes. `characters` is -1 until asked for; `cursor` remembers a
 * place of a text that is not ASCII, as `character << 32 | byte`; in a long one
 * it is instead the negated address of an index of byte positions. `Bytes` have
 * the same layout and use neither. */
typedef struct { int64_t rc; int64_t len; int64_t characters; int64_t cursor; char data[]; } Text;
typedef struct { int64_t rc; int64_t len; int64_t cap; Val *items; } List;
typedef struct {
    int64_t rc; int64_t len; int64_t cap;
    Val *keys; Val *values;
    int64_t buckets; int32_t *index; /* open addressing, entry + 1 */
    const RoseType *key;
    /* Entries in order, `len` live ones among the first `used` slots. */
    int64_t used;
    unsigned char *gone;
    int64_t recent; /* the entry found last: a hint, checked before use */
} Map;

static inline bool rose_entry(const Map *m, int64_t slot) { return !m->gone || !m->gone[slot]; }
typedef struct { int64_t rc; Val fields[]; } Record;
typedef struct { int64_t rc; int64_t tag; Val fields[]; } Union;
typedef struct { int64_t rc; Val value; } Box;
/* A resource: `close` runs when the last reference goes. */
typedef struct Handle { int64_t rc; void (*close)(struct Handle *); int64_t descriptor; } Handle;

#define PTR(type, v) ((type *)(intptr_t)(v))
#define VAL(p) ((Val)(intptr_t)(p))
#define DECIMAL_SCALE 1000000

/* memory.c */
extern bool rose_threaded;
void rose_start_threads(void);
void *rose_alloc(size_t size);
void *rose_realloc(void *p, size_t size);
void rose_free(void *p);
void rose_retain(Val v);
void rose_release(Val v, const RoseType *t);
void rose_unique(Val *slot, const RoseType *t);
Val rose_box(Val v);
Val rose_record(int64_t fields);
void rose_leak_report(void);
bool rose_heap(const RoseType *t);
/* A variant that only carries the value of an interface. */
#define ROSE_WRAPS(variant) ((variant)->count == 1 && !(variant)->fields[0].name[0])

/* text.c */
Val rose_text(const char *data, int64_t len);
Val rose_cstring(const char *s);
int64_t rose_text_compare(Val a, Val b);

/* list.c, map.c */
Val rose_list_new(int64_t capacity);
void rose_list_push(Val list, Val item);
Val rose_map_new(const RoseType *key);
int64_t rose_map_find(Val map, Val key);
void rose_map_set(Val map, Val key, Val value, const RoseType *t);

/* value.c */
int64_t rose_equals(Val a, Val b, const RoseType *t);
int64_t rose_text_equals(Val a, Val b);
void rose_text_forget(Text *t);
Val rose_show(Val v, const RoseType *t);

/* net.c */
int rose_dial(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error);
void *rose_tls_client(int socket, const char *name);
int rose_tls_read(void *session, void *to, int n);
int rose_tls_write(void *session, const void *from, int n);
int rose_tls_pending(void *session);
void rose_tls_close(void *session);

/* websocket.c */
void rose_websocket_forget(void);
bool rose_websocket_pending(void);
void rose_websocket_run(int socket, void *tls, const char *early, size_t n);
void rose_websockets_stop(void);

/* buffer.c */
typedef struct { char *data; size_t len, cap; } Buffer;
void rose_buffer_add(Buffer *b, const char *s, size_t n);
void rose_buffer_str(Buffer *b, const char *s);
void rose_buffer_quoted(Buffer *b, const char *s, size_t n);
void rose_buffer_hex(Buffer *b, const char *s, size_t n);
#define ROSE_SCALAR 64
size_t rose_format_scalar(char *out, Val v, int64_t kind);
void rose_buffer_scalar(Buffer *b, Val v, int64_t kind);
Val rose_buffer_text(Buffer *b);

/* report.c */
/* Where a panic of this thread goes back to, instead of ending the program. */
extern _Thread_local jmp_buf *rose_recovery;
_Noreturn void rose_panic(const char *message, const char *at);
/* Set `*error` to the `Error { message }` of a library, and return 0. */
Val rose_error(const char *message, Val *error);
/* The same for `http.Error { status, message }`, with no status. */
Val rose_status_error(const char *message, Val *error);

/* system.c */
void rose_guard_stack(void);

/* task.c */
bool rose_cancelled(void);
extern int rose_running;

extern const RoseType rose_type_text;
extern const RoseType rose_type_integer;
#endif
