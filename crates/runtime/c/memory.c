#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rose.h"

static int64_t live;
/* Set before `main` when the leak detector is on. */
static bool counting;
const RoseType rose_type_text = { K_TEXT, "Text", 0, 0, 0, 0 };
const RoseType rose_type_integer = { K_INTEGER, "Integer", 0, 0, 0, 0 };

void *rose_alloc(size_t size) {
    void *p = calloc(1, size ? size : 1);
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
    free(p);
}

void rose_leak_report(void) {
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

void rose_release(Val v, const RoseType *t) {
    if (!dropped(v, t)) return;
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

static Val clone(Val v, const RoseType *t) {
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
void rose_unique(Val *slot, const RoseType *t) {
    Val v = *slot;
    if (__atomic_load_n(PTR(int64_t, v), __ATOMIC_ACQUIRE) == 1) return;
    *slot = clone(v, t);
    rose_release(v, t);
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
