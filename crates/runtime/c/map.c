/* Insertion-ordered hash map; keys are compared by value. */
#include <string.h>
#include <sys/random.h>
#include "rose.h"

#define M(v) PTR(Map, v)

/* Seeded so that outside input cannot force collisions. */
static uint64_t seed;

__attribute__((constructor)) static void seed_hash(void) {
    if (getrandom(&seed, sizeof seed, 0) != sizeof seed) seed = 0x9E3779B97F4A7C15ull;
}

static uint64_t mix(uint64_t h, uint64_t value) {
    return (h ^ value) * 0x100000001b3ull;
}

/* Equal values hash the same: it follows rose_equals. */
static uint64_t hash(uint64_t h, Val v, const RoseType *t) {
    switch (t->kind) {
    case K_BYTES:
    case K_TEXT:
        for (int64_t i = 0; i < PTR(Text, v)->len; i++) h = mix(h, (unsigned char)PTR(Text, v)->data[i]);
        return mix(h, (uint64_t)PTR(Text, v)->len);
    case K_LIST:
        for (int64_t i = 0; i < PTR(List, v)->len; i++) h = hash(h, PTR(List, v)->items[i], t->a);
        return mix(h, (uint64_t)PTR(List, v)->len);
    case K_OPTIONAL: return v ? hash(mix(h, 1), PTR(Box, v)->value, t->a) : mix(h, 0);
    case K_RECORD:
        for (int64_t i = 0; i < t->variants[0].count; i++) h = hash(h, PTR(Record, v)->fields[i], t->variants[0].fields[i].type);
        return h;
    case K_UNION: {
        Union *u = PTR(Union, v);
        const RoseVariant *variant = &t->variants[u->tag];
        h = mix(h, (uint64_t)u->tag);
        for (int64_t i = 0; i < variant->count; i++) h = hash(h, u->fields[i], variant->fields[i].type);
        return h;
    }
    case K_MAP: { /* equality ignores the order, so the sum must too */
        uint64_t sum = 0;
        for (int64_t i = 0; i < PTR(Map, v)->len; i++)
            sum += hash(hash(h, PTR(Map, v)->keys[i], t->a), PTR(Map, v)->values[i], t->b);
        return mix(mix(h, sum), (uint64_t)PTR(Map, v)->len);
    }
    default: return mix(h, (uint64_t)v * 0xff51afd7ed558ccdull);
    }
}

static uint64_t bucket(const Map *m, Val key) {
    uint64_t h = hash(1469598103934665603ull ^ seed, key, m->key);
    return (h ^ (h >> 32)) & (uint64_t)(m->buckets - 1);
}

Val rose_map_new(const RoseType *key) {
    Map *m = rose_alloc(sizeof(Map));
    m->rc = 1;
    m->key = key;
    return VAL(m);
}

static void place(Map *m, int64_t entry) {
    uint64_t at = bucket(m, m->keys[entry]);
    while (m->index[at]) at = (at + 1) & (uint64_t)(m->buckets - 1);
    m->index[at] = (int32_t)(entry + 1);
}

static void reindex(Map *m) {
    rose_free(m->index);
    while (m->buckets < (m->len + 1) * 2) m->buckets = m->buckets ? m->buckets * 2 : 8;
    m->index = rose_alloc((size_t)m->buckets * sizeof(int32_t));
    for (int64_t i = 0; i < m->len; i++) place(m, i);
}

int64_t rose_map_find(Val v, Val key) {
    Map *m = M(v);
    if (!m->buckets) return -1;
    uint64_t at = bucket(m, key);
    while (m->index[at]) {
        int64_t entry = m->index[at] - 1;
        if (rose_equals(m->keys[entry], key, m->key)) return entry;
        at = (at + 1) & (uint64_t)(m->buckets - 1);
    }
    return -1;
}

/* Takes ownership of key and value; the map must be unique. */
void rose_map_set(Val v, Val key, Val value, const RoseType *t) {
    Map *m = M(v);
    int64_t found = rose_map_find(v, key);
    if (found >= 0) {
        rose_release(m->values[found], t->b);
        m->values[found] = value;
        rose_release(key, t->a);
        return;
    }
    if (m->len == m->cap) {
        m->cap = m->cap ? m->cap * 2 : 4;
        m->keys = rose_realloc(m->keys, (size_t)m->cap * sizeof(Val));
        m->values = rose_realloc(m->values, (size_t)m->cap * sizeof(Val));
    }
    m->keys[m->len] = key;
    m->values[m->len] = value;
    m->len++;
    if (m->buckets < m->len * 2) reindex(m);
    else place(m, m->len - 1);
}

/* Address of an existing value; reading a missing key aborts. */
Val *rose_map_slot(Val v, Val key, const char *at) {
    int64_t found = rose_map_find(v, key);
    if (found < 0) rose_panic("the key is not in the map (use `.get`)", at);
    return &M(v)->values[found];
}

/* shortcut: removal is O(n) to keep insertion order; use tombstones if it matters. */
void rose_map_remove(Val v, Val key, const RoseType *t) {
    Map *m = M(v);
    int64_t found = rose_map_find(v, key);
    if (found < 0) return;
    rose_release(m->keys[found], t->a);
    rose_release(m->values[found], t->b);
    size_t after = (size_t)(m->len - found - 1) * sizeof(Val);
    memmove(m->keys + found, m->keys + found + 1, after);
    memmove(m->values + found, m->values + found + 1, after);
    m->len--;
    reindex(m);
}

Val rose_map_get(Val v, Val key, const RoseType *t) {
    int64_t found = rose_map_find(v, key);
    if (found < 0) return 0;
    if (rose_heap(t->b)) rose_retain(M(v)->values[found]);
    return rose_box(M(v)->values[found]);
}

int64_t rose_map_has(Val v, Val key) { return rose_map_find(v, key) >= 0; }

Val rose_map_keys(Val v, const RoseType *t) {
    Val out = rose_list_new(M(v)->len);
    for (int64_t i = 0; i < M(v)->len; i++) {
        if (rose_heap(t->a)) rose_retain(M(v)->keys[i]);
        rose_list_push(out, M(v)->keys[i]);
    }
    return out;
}

Val rose_map_values(Val v, const RoseType *t) {
    Val out = rose_list_new(M(v)->len);
    for (int64_t i = 0; i < M(v)->len; i++) {
        if (rose_heap(t->b)) rose_retain(M(v)->values[i]);
        rose_list_push(out, M(v)->values[i]);
    }
    return out;
}
