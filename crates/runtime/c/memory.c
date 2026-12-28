#include <pthread.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rose.h"

static int64_t live;
/* Set before `main` when the leak detector is on. */
static bool counting;
const RoseType rose_type_text = { K_TEXT, "Text", 0, 0, 0, 0 };
const RoseType rose_type_integer = { K_INTEGER, "Integer", 0, 0, 0, 0 };

/* Small objects come and go by the million, far more than `malloc` keeps at
 * hand. Each thread holds on to what it frees, by the size `malloc` really
 * gave. The address sanitizer must see every free, so it gets none of this. */
#define LARGEST 120
#define CLASSES ((LARGEST + 8) / 16)
/* Per size: generous for a program of one thread, small once there are many. */
#define KEPT (rose_threaded ? 1000 : 100000)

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

void *rose_alloc(size_t size) {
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
    if (!p) rose_panic("out of memory", "");
    if (counting) __atomic_add_fetch(&live, 1, __ATOMIC_RELAXED);
    return p;
}

void *rose_realloc(void *p, size_t size) {
    if (!p) return rose_alloc(size);
    void *q = realloc(p, size ? size : 1);
    if (!q) rose_panic("out of memory", "");
    return q;
}

void rose_free(void *p) {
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

void rose_leak_report(void) {
    if (counting) drop_constants();
    if (counting && live != 0) {
        fprintf(stderr, "leak: %lld objects not freed\n", (long long)live);
        _Exit(99);
    }
}

__attribute__((constructor)) static void start_counting(void) { counting = getenv("ROSE_LEAKCHECK") != 0; }

bool rose_heap(const RoseType *t) { return t->kind >= K_TEXT; }

/* Set before the first thread starts and never cleared: until then counters
 * need no atomic operations, which are far slower than plain ones. */
bool rose_threaded;

/* Written only by the first thread creator: later ones must not race readers. */
void rose_start_threads(void) {
    if (!rose_threaded) rose_threaded = true;
}

/* Negative for immortal objects. Atomic because other threads may be counting. */
static bool immortal(Val v) { return __atomic_load_n(PTR(int64_t, v), __ATOMIC_RELAXED) < 0; }

void rose_retain(Val v) {
    if (!v || immortal(v)) return;
    if (rose_threaded) __atomic_add_fetch(PTR(int64_t, v), 1, __ATOMIC_RELAXED);
    else ++*PTR(int64_t, v);
}

/* Freeing recurses into the children. Past this depth they wait in a queue
 * instead, so that a long linked structure cannot exhaust the stack. */
#define DEPTH 2000

typedef struct { Val value; const RoseType *type; } Pending;
static _Thread_local Pending *pending;
static _Thread_local size_t waiting, room;
static _Thread_local int depth;

/* True when this was the last reference, so the object must be destroyed. */
static bool dropped(Val v, const RoseType *t) {
    if (!v || !rose_heap(t) || immortal(v)) return false;
    int64_t left = rose_threaded ? __atomic_sub_fetch(PTR(int64_t, v), 1, __ATOMIC_ACQ_REL) : --*PTR(int64_t, v);
    return left == 0;
}

static void destroy(Val v, const RoseType *t);

static void release_fields(Val *fields, const RoseVariant *variant) {
    for (int64_t i = 0; i < variant->count; i++) rose_release(fields[i], variant->fields[i].type);
}

static void destroy(Val v, const RoseType *t) {
    switch (t->kind) {
    case K_HANDLE: PTR(Handle, v)->close(PTR(Handle, v)); break;
    case K_TEXT: rose_text_forget(PTR(Text, v)); break;
    case K_LIST: {
        List *l = PTR(List, v);
        if (rose_heap(t->a)) for (int64_t i = 0; i < l->len; i++) rose_release(l->items[i], t->a);
        rose_free(l->items);
        break;
    }
    case K_MAP: {
        Map *m = PTR(Map, v);
        for (int64_t i = 0; i < m->used; i++) {
            if (!rose_entry(m, i)) continue;
            rose_release(m->keys[i], t->a);
            rose_release(m->values[i], t->b);
        }
        rose_free(m->keys);
        rose_free(m->values);
        rose_free(m->index);
        rose_free(m->gone);
        break;
    }
    case K_OPTIONAL: rose_release(PTR(Box, v)->value, t->a); break;
    case K_RECORD: release_fields(PTR(Record, v)->fields, &t->variants[0]); break;
    case K_FUNCTION: {
        Record *closure = PTR(Record, v);
        const RoseType *captures = PTR(const RoseType, closure->fields[1]);
        release_fields(closure->fields + 2, &captures->variants[0]);
        break;
    }
    case K_UNION: release_fields(PTR(Union, v)->fields, &t->variants[PTR(Union, v)->tag]); break;
    }
    rose_free(PTR(void, v));
}

/* Out of line, so that the common case, a count going down, saves no registers
 * and can be inlined where it is used. */
__attribute__((noinline)) static void release_last(Val v, const RoseType *t);

void rose_release(Val v, const RoseType *t) {
    if (__builtin_expect(dropped(v, t), 0)) release_last(v, t);
}

static void release_last(Val v, const RoseType *t) {
    if (depth >= DEPTH) {
        if (waiting == room) {
            room = room ? room * 2 : 64;
            pending = realloc(pending, room * sizeof *pending);
            if (!pending) rose_panic("out of memory", "");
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

static void retain_if(Val v, const RoseType *t) {
    if (rose_heap(t)) rose_retain(v);
}

static Val duplicate(Val v, const RoseType *t) {
    switch (t->kind) {
    case K_LIST: {
        List *l = PTR(List, v);
        Val out = rose_list_new(l->len);
        for (int64_t i = 0; i < l->len; i++) {
            retain_if(l->items[i], t->a);
            rose_list_push(out, l->items[i]);
        }
        return out;
    }
    case K_MAP: {
        Map *m = PTR(Map, v);
        Val out = rose_map_new(m->key);
        for (int64_t i = 0; i < m->used; i++) {
            if (!rose_entry(m, i)) continue;
            retain_if(m->keys[i], t->a);
            retain_if(m->values[i], t->b);
            rose_map_set(out, m->keys[i], m->values[i], t);
        }
        return out;
    }
    case K_RECORD: {
        const RoseVariant *variant = &t->variants[0];
        Val out = rose_record(variant->count);
        for (int64_t i = 0; i < variant->count; i++) {
            PTR(Record, out)->fields[i] = PTR(Record, v)->fields[i];
            retain_if(PTR(Record, v)->fields[i], variant->fields[i].type);
        }
        return out;
    }
    default: rose_panic("this value cannot be copied", "");
    }
}

/* Copy on write: leaves `*slot` with a value nobody else can see. */
__attribute__((noinline)) static void copy_shared(Val *slot, const RoseType *t) {
    Val v = *slot;
    *slot = duplicate(v, t);
    rose_release(v, t);
}

void rose_unique(Val *slot, const RoseType *t) {
    if (__builtin_expect(__atomic_load_n(PTR(int64_t, *slot), __ATOMIC_ACQUIRE) != 1, 0)) copy_shared(slot, t);
}

/* Constants are built on first use and live as long as the program. */
typedef struct Root { Val value; const RoseType *type; struct Root *next; } Root;
static Root *roots;
static pthread_mutex_t building = PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP;

Val rose_constant(Val *slot, Val (*make)(void), const RoseType *t) {
    Val v = __atomic_load_n(slot, __ATOMIC_ACQUIRE);
    if (v) return v;
    pthread_mutex_lock(&building);
    v = *slot;
    if (!v) {
        v = make();
        if (v && rose_heap(t) && !immortal(v)) {
            *PTR(int64_t, v) = -1;
            Root *root = malloc(sizeof *root);
            if (!root) rose_panic("out of memory", "");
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
        rose_release(root->value, root->type);
        free(root);
    }
}

Val rose_box(Val v) {
    Box *b = rose_alloc(sizeof(Box));
    b->rc = 1;
    b->value = v;
    return VAL(b);
}

Val rose_record(int64_t fields) {
    Record *r = rose_alloc(sizeof(Record) + (size_t)fields * sizeof(Val));
    r->rc = 1;
    return VAL(r);
}
