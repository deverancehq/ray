#include <pthread.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ray.h"

static int64_t live;
/* Set before `main` when the leak detector is on. */
static bool counting;
const RayType ray_type_text = { K_TEXT, "Text", 0, 0, 0, 0 };
const RayType ray_type_integer = { K_INTEGER, "Integer", 0, 0, 0, 0 };

/* Small objects come and go by the million, far more than `malloc` keeps at
 * hand. Each thread holds on to what it frees, by the size `malloc` really
 * gave. The address sanitizer must see every free, so it gets none of this. */
#define LARGEST 120
#define CLASSES ((LARGEST + 8) / 16)
/* Per size: generous for a program of one thread, small once there are many. */
#define KEPT (ray_threaded ? 1000 : 100000)

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define NO_CACHE 1
#endif
#endif

typedef struct Spare { struct Spare *next; } Spare;
static _Thread_local struct { Spare *first; int count; } spare[CLASSES];
static _Thread_local bool registered;
static pthread_key_t leaving;

/* A thread that ends gives everything back. */
static void drain(void *unused) {
    (void)unused;
    for (int i = 0; i < CLASSES; i++) {
        while (spare[i].first) {
            Spare *next = spare[i].first->next;
            free(spare[i].first);
            spare[i].first = next;
        }
        spare[i].count = 0;
    }
}

__attribute__((constructor)) static void prepare_cache(void) { pthread_key_create(&leaving, drain); }

void *ray_alloc(size_t size) {
    void *p = 0;
#ifndef NO_CACHE
    if (size && size <= LARGEST) {
        /* `malloc` gives 24, 40, 56...: the class that fits. */
        size_t i = size <= 24 ? 0 : (size - 9) / 16;
        if (spare[i].first) {
            p = spare[i].first;
            spare[i].first = spare[i].first->next;
            spare[i].count--;
            memset(p, 0, size);
        }
    }
#endif
    if (!p) p = calloc(1, size ? size : 1);
    if (!p) ray_panic("out of memory", "");
    if (counting) __atomic_add_fetch(&live, 1, __ATOMIC_RELAXED);
    return p;
}

void *ray_realloc(void *p, size_t size) {
    if (!p) return ray_alloc(size);
    void *q = realloc(p, size ? size : 1);
    if (!q) ray_panic("out of memory", "");
    return q;
}

void ray_free(void *p) {
    if (!p) return;
    if (counting) __atomic_sub_fetch(&live, 1, __ATOMIC_RELAXED);
#ifndef NO_CACHE
    size_t usable = malloc_usable_size(p);
    if (usable >= 24 && usable <= LARGEST) {
        size_t i = (usable - 24) / 16;
        if (spare[i].count < KEPT) {
            if (!registered) {
                registered = true;
                pthread_setspecific(leaving, spare);
            }
            Spare *kept = p;
            kept->next = spare[i].first;
            spare[i].first = kept;
            spare[i].count++;
            return;
        }
    }
#endif
    free(p);
}

static void drop_constants(void);

void ray_leak_report(void) {
    if (counting) drop_constants();
    if (counting && live != 0) {
        fprintf(stderr, "leak: %lld objects not freed\n", (long long)live);
        _Exit(99);
    }
}

__attribute__((constructor)) static void start_counting(void) { counting = getenv("RAY_LEAKCHECK") != 0; }

bool ray_holds(Val v, const RayType *t) {
    if (!t->valid) return true;
    if (ray_heap(t)) ray_retain(v); /* the condition releases what it is given */
    return t->valid(v) != 0;
}

bool ray_heap(const RayType *t) { return t->kind >= K_TEXT || t->kind == K_DECIMAL; }

/* Set before the first thread starts and never cleared: until then counters
 * need no atomic operations, which are far slower than plain ones. */
bool ray_threaded;

static int cost_on;
static long long cost_copies;

void ray_cost_enable(void) { cost_on = 1; }

void ray_cost_report(void) {
    if (cost_on) fprintf(stderr, "copies: %lld\n", __atomic_load_n(&cost_copies, __ATOMIC_RELAXED));
}

__attribute__((destructor)) static void report_costs(void) { ray_cost_report(); }

/* Written only by the first thread creator: later ones must not race readers. */
void ray_start_threads(void) {
    ray_chunk_keep(); /* a new thread may be handed it */
    if (!ray_threaded) ray_threaded = true;
}

/* Negative for immortal objects. Atomic because other threads may be counting.
 * An odd value is a `Decimal` held inline: there is no object to count. */
static bool immortal(Val v) { return (v & 1) || __atomic_load_n(PTR(int64_t, v), __ATOMIC_RELAXED) < 0; }

void ray_retain(Val v) {
    if (!v || immortal(v)) return;
    if (cost_on) __atomic_add_fetch(&cost_copies, 1, __ATOMIC_RELAXED);
    if (ray_threaded) __atomic_add_fetch(PTR(int64_t, v), 1, __ATOMIC_RELAXED);
    else ++*PTR(int64_t, v);
}

/* Freeing recurses into the children. Past this depth they wait in a queue
 * instead, so that a long linked structure cannot exhaust the stack. */
#define DEPTH 2000

typedef struct { Val value; const RayType *type; } Pending;
static _Thread_local Pending *pending;
static _Thread_local size_t waiting, room;
static _Thread_local int depth;

/* True when this was the last reference, so the object must be destroyed. */
static bool dropped(Val v, const RayType *t) {
    if (!v || !ray_heap(t) || immortal(v)) return false;
    int64_t left = ray_threaded ? __atomic_sub_fetch(PTR(int64_t, v), 1, __ATOMIC_ACQ_REL) : --*PTR(int64_t, v);
    return left == 0;
}

static void destroy(Val v, const RayType *t);

static void release_fields(Val *fields, const RayVariant *variant) {
    for (int64_t i = 0; i < variant->count; i++) ray_release(fields[i], variant->fields[i].type);
}

static void destroy(Val v, const RayType *t) {
    switch (t->kind) {
    case K_HANDLE: PTR(Handle, v)->close(PTR(Handle, v)); break;
    case K_BYTES:
    case K_TEXT: ray_text_forget(PTR(Text, v)); break;
    case K_LIST: {
        List *l = PTR(List, v);
        if (ray_heap(t->a)) for (int64_t i = 0; i < l->len; i++) ray_release(l->items[i], t->a);
        ray_free(l->items);
        break;
    }
    case K_MAP: {
        Map *m = PTR(Map, v);
        for (int64_t i = 0; i < m->used; i++) {
            if (!ray_entry(m, i)) continue;
            ray_release(m->keys[i], t->a);
            ray_release(m->values[i], t->b);
        }
        ray_free(m->keys);
        ray_free(m->values);
        ray_free(m->index);
        ray_free(m->gone);
        break;
    }
    case K_OPTIONAL: ray_release(PTR(Box, v)->value, t->a); break;
    case K_RECORD: release_fields(PTR(Record, v)->fields, &t->variants[0]); break;
    case K_FUNCTION: {
        Record *closure = PTR(Record, v);
        const RayType *captures = PTR(const RayType, closure->fields[1]);
        release_fields(closure->fields + 2, &captures->variants[0]);
        break;
    }
    case K_UNION: release_fields(PTR(Union, v)->fields, &t->variants[PTR(Union, v)->tag]); break;
    }
    ray_free(PTR(void, v));
}

/* Out of line, so that the common case, a count going down, saves no registers
 * and can be inlined where it is used. */
__attribute__((noinline)) static void release_last(Val v, const RayType *t);

void ray_release(Val v, const RayType *t) {
    if (__builtin_expect(dropped(v, t), 0)) release_last(v, t);
}

static void release_last(Val v, const RayType *t) {
    if (depth >= DEPTH) {
        if (waiting == room) {
            room = room ? room * 2 : 64;
            pending = realloc(pending, room * sizeof *pending);
            if (!pending) ray_panic("out of memory", "");
        }
        pending[waiting++] = (Pending){ v, t };
        return;
    }
    depth++;
    destroy(v, t);
    depth--;
    if (depth || !pending) return;
    /* Back at the top: finish what was too deep. */
    while (waiting) {
        Pending next = pending[--waiting];
        depth++;
        destroy(next.value, next.type);
        depth--;
    }
    free(pending);
    pending = 0;
    room = 0;
}

static void retain_if(Val v, const RayType *t) {
    if (ray_heap(t)) ray_retain(v);
}

static Val duplicate(Val v, const RayType *t) {
    switch (t->kind) {
    case K_LIST: {
        List *l = PTR(List, v);
        Val out = ray_list_new(l->len);
        for (int64_t i = 0; i < l->len; i++) {
            retain_if(l->items[i], t->a);
            ray_list_push(out, l->items[i]);
        }
        return out;
    }
    case K_MAP: {
        Map *m = PTR(Map, v);
        Val out = ray_map_new(m->key);
        for (int64_t i = 0; i < m->used; i++) {
            if (!ray_entry(m, i)) continue;
            retain_if(m->keys[i], t->a);
            retain_if(m->values[i], t->b);
            ray_map_set(out, m->keys[i], m->values[i], t);
        }
        return out;
    }
    case K_RECORD: {
        const RayVariant *variant = &t->variants[0];
        Val out = ray_record(variant->count);
        for (int64_t i = 0; i < variant->count; i++) {
            PTR(Record, out)->fields[i] = PTR(Record, v)->fields[i];
            retain_if(PTR(Record, v)->fields[i], variant->fields[i].type);
        }
        return out;
    }
    case K_BYTES: return ray_text(ray_data(PTR(Text, v)), PTR(Text, v)->len);
    default: ray_panic("this value cannot be copied", "");
    }
}

/* Copy on write: leaves `*slot` with a value nobody else can see. */
__attribute__((noinline)) static void copy_shared(Val *slot, const RayType *t) {
    Val v = *slot;
    *slot = duplicate(v, t);
    ray_release(v, t);
}

void ray_unique(Val *slot, const RayType *t) {
    if (__builtin_expect(__atomic_load_n(PTR(int64_t, *slot), __ATOMIC_ACQUIRE) != 1, 0)) copy_shared(slot, t);
}

/* Constants are built on first use and live as long as the program. */
typedef struct Root { Val value; const RayType *type; struct Root *next; } Root;
static Root *roots;
static pthread_mutex_t building = PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP;

Val ray_constant(Val *slot, Val (*make)(void), const RayType *t) {
    Val v = __atomic_load_n(slot, __ATOMIC_ACQUIRE);
    if (v) return v;
    pthread_mutex_lock(&building);
    v = *slot;
    if (!v) {
        v = make();
        if (v && ray_heap(t) && !immortal(v)) {
            *PTR(int64_t, v) = -1;
            Root *root = malloc(sizeof *root);
            if (!root) ray_panic("out of memory", "");
            *root = (Root){ v, t, roots };
            roots = root;
        }
        __atomic_store_n(slot, v, __ATOMIC_RELEASE);
    }
    pthread_mutex_unlock(&building);
    return v;
}

/* For the leak detector: newest first, as a constant may hold an older one. */
static void drop_constants(void) {
    while (roots) {
        Root *root = roots;
        roots = root->next;
        *PTR(int64_t, root->value) = 1;
        ray_release(root->value, root->type);
        free(root);
    }
}

Val ray_box(Val v) {
    Box *b = ray_alloc(sizeof(Box));
    b->rc = 1;
    b->value = v;
    return VAL(b);
}

Val ray_record(int64_t fields) {
    Record *r = ray_alloc(sizeof(Record) + (size_t)fields * sizeof(Val));
    r->rc = 1;
    return VAL(r);
}
