/* Insertion-ordered hash map; keys are compared by value. */
#include <string.h>
#include <sys/random.h>
#include "ray.h"

#define M(v) PTR(Map, v)

/* Seeded so that outside input cannot force collisions. */
static uint64_t seed;

__attribute__((constructor)) static void seed_hash(void) {
    if (getrandom(&seed, sizeof seed, 0) != sizeof seed) seed = 0x9E3779B97F4A7C15ull;
}

static uint64_t mix(uint64_t h, uint64_t value) {
    return (h ^ value) * 0x100000001b3ull;
}

/* Equal values hash the same: it follows ray_equals. */
static uint64_t hash(uint64_t h, Val v, const RayType *t) {
    switch (t->kind) {
    case K_DECIMAL: {
        __int128 value = ray_decimal_value(v);
        return mix(mix(h, (uint64_t)value), (uint64_t)(value >> 64));
    }
    case K_BYTES:
    case K_TEXT:
        for (int64_t i = 0; i < PTR(Text, v)->len; i++) h = mix(h, (unsigned char)ray_data(PTR(Text, v))[i]);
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
        const RayVariant *variant = &t->variants[u->tag];
        h = mix(h, (uint64_t)u->tag);
        for (int64_t i = 0; i < variant->count; i++) h = hash(h, u->fields[i], variant->fields[i].type);
        return h;
    }
    case K_MAP: { /* equality ignores the order, so the sum must too */
        uint64_t sum = 0;
        const Map *m = PTR(Map, v);
        for (int64_t i = 0; i < m->used; i++)
            if (ray_entry(m, i)) sum += hash(hash(h, m->keys[i], t->a), m->values[i], t->b);
        return mix(mix(h, sum), (uint64_t)PTR(Map, v)->len);
    }
    default: return mix(h, (uint64_t)v * 0xff51afd7ed558ccdull);
    }
}

/* Keys that are their own value need no walk of their type. */
static bool scalar(const RayType *t) { return t->kind == K_INTEGER || t->kind == K_BOOLEAN; }

static uint64_t bucket(const Map *m, Val key) {
    if (scalar(m->key)) {
        uint64_t x = ((uint64_t)key ^ seed) * 0x9E3779B97F4A7C15ull;
        return (x ^ (x >> 32)) & (uint64_t)(m->buckets - 1);
    }
    uint64_t h = hash(1469598103934665603ull ^ seed, key, m->key);
    return (h ^ (h >> 32)) & (uint64_t)(m->buckets - 1);
}

Val ray_map_new(const RayType *key) {
    Map *m = ray_alloc(sizeof(Map));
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
    ray_free(m->index);
    while (m->buckets < (m->used + 1) * 2) m->buckets = m->buckets ? m->buckets * 2 : 8;
    m->index = ray_alloc((size_t)m->buckets * sizeof(int32_t));
    for (int64_t i = 0; i < m->used; i++)
        if (ray_entry(m, i)) place(m, i);
}

/* Closes the gaps, keeping the order. */
static void compact(Map *m) {
    int64_t to = 0;
    for (int64_t i = 0; i < m->used; i++) {
        if (!ray_entry(m, i)) continue;
        m->keys[to] = m->keys[i];
        m->values[to] = m->values[i];
        to++;
    }
    m->used = to;
    ray_free(m->gone);
    m->gone = 0;
    m->buckets = 0;
    reindex(m);
}

int64_t ray_map_find(Val v, Val key) {
    Map *m = M(v);
    if (!m->buckets) return -1;
    bool plain = scalar(m->key);
    /* `has`, then read, then write: the same key several times in a row. */
    int64_t recent = __atomic_load_n(&m->recent, __ATOMIC_RELAXED);
    if (plain && recent < m->used && m->keys[recent] == key && ray_entry(m, recent)) return recent;
    uint64_t at = bucket(m, key);
    while (m->index[at]) {
        int64_t entry = m->index[at] - 1;
        if (ray_entry(m, entry) && (plain ? m->keys[entry] == key : ray_equals(m->keys[entry], key, m->key))) {
            __atomic_store_n(&m->recent, entry, __ATOMIC_RELAXED);
            return entry;
        }
        at = (at + 1) & (uint64_t)(m->buckets - 1);
    }
    return -1;
}

/* Takes ownership of key and value; the map must be unique. */
void ray_map_set(Val v, Val key, Val value, const RayType *t) {
    Map *m = M(v);
    int64_t found = ray_map_find(v, key);
    if (found >= 0) {
        ray_release(m->values[found], t->b);
        m->values[found] = value;
        ray_release(key, t->a);
        return;
    }
    if (m->used == m->cap) {
        int64_t cap = m->cap ? m->cap * 2 : 4;
        m->keys = ray_realloc(m->keys, (size_t)cap * sizeof(Val));
        m->values = ray_realloc(m->values, (size_t)cap * sizeof(Val));
        if (m->gone) {
            m->gone = ray_realloc(m->gone, (size_t)cap);
            memset(m->gone + m->cap, 0, (size_t)(cap - m->cap));
        }
        m->cap = cap;
    }
    m->keys[m->used] = key;
    m->values[m->used] = value;
    m->used++;
    m->len++;
    if (m->buckets < m->used * 2) reindex(m);
    else place(m, m->used - 1);
}

/* Address of an existing value; reading a missing key aborts. */
Val *ray_map_slot(Val v, Val key, const char *at) {
    int64_t found = ray_map_find(v, key);
    if (found < 0) ray_panic("the key is not in the map (use `.get`)", at);
    return &M(v)->values[found];
}

void ray_map_remove(Val v, Val key, const RayType *t) {
    Map *m = M(v);
    int64_t found = ray_map_find(v, key);
    if (found < 0) return;
    ray_release(m->keys[found], t->a);
    ray_release(m->values[found], t->b);
    if (!m->gone) m->gone = ray_alloc((size_t)m->cap);
    m->gone[found] = 1;
    m->len--;
    if (m->len * 2 < m->used) compact(m);
}

Val ray_map_get(Val v, Val key, const RayType *t) {
    int64_t found = ray_map_find(v, key);
    if (found < 0) return 0;
    if (ray_heap(t->b)) ray_retain(M(v)->values[found]);
    return ray_box(M(v)->values[found]);
}

int64_t ray_map_has(Val v, Val key) { return ray_map_find(v, key) >= 0; }

Val ray_map_keys(Val v, const RayType *t) {
    Val out = ray_list_new(M(v)->len);
    for (int64_t i = 0; i < M(v)->used; i++) {
        if (!ray_entry(M(v), i)) continue;
        if (ray_heap(t->a)) ray_retain(M(v)->keys[i]);
        ray_list_push(out, M(v)->keys[i]);
    }
    return out;
}

Val ray_map_values(Val v, const RayType *t) {
    Val out = ray_list_new(M(v)->len);
    for (int64_t i = 0; i < M(v)->used; i++) {
        if (!ray_entry(M(v), i)) continue;
        if (ray_heap(t->b)) ray_retain(M(v)->values[i]);
        ray_list_push(out, M(v)->values[i]);
    }
    return out;
}
