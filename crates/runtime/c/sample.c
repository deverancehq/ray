/* The values a test with parameters is run with: the same ones every run,
 * unless RAY_TEST_SEED (set by `rayline test --seed`) says otherwise. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ray.h"

enum { CASES = 100, ATTEMPTS = 1000, DEPTH = 4 };

static uint64_t state;
static int current;
static Buffer used; /* `a = 1, b = "x"` of the case being run */
static int limit = -1; /* how large a value may be while looking for a small failure */

/* The name is part of the message, not where the panic happened. */
static _Noreturn void panic_for(const char *message, const char *name) {
    char text[512];
    snprintf(text, sizeof text, "%s%s", message, name);
    ray_panic(text, "");
}

static uint64_t next(void) {
    uint64_t x = (state += 0x9E3779B97F4A7C15ull);
    x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9ull;
    x = (x ^ (x >> 27)) * 0x94D049BB133111EBull;
    return x ^ (x >> 31);
}

static int64_t below(int64_t bound) { return (int64_t)(next() % (uint64_t)bound); }

/* Mostly small, with the edges now and then. */
static int64_t whole(void) {
    if (limit >= 0) return below(2 * limit + 1) - limit;
    static const int64_t edges[] = { 0, 1, -1, 2, INT64_MAX, INT64_MIN };
    switch (below(8)) {
    case 0: return edges[below(sizeof edges / sizeof *edges)];
    case 1: return (int64_t)next();
    case 2: return below(2000001) - 1000000;
    default: return below(201) - 100;
    }
}

static Val text(void) {
    static const char *const pieces[] = { "a", "b", "z", "A", "0", "7", " ", "-", "_", "@", ".", "\"", "\\", "\n",
                                          "ñ", "é", "€", "🌹" };
    Buffer out = {0};
    int64_t length = limit >= 0 ? below(limit + 1) : below(4) ? below(8) : below(40);
    for (int64_t i = length; i > 0; i--)
        ray_buffer_str(&out, pieces[below(sizeof pieces / sizeof *pieces)]);
    Val made = ray_text(out.data ? out.data : "", (int64_t)out.len);
    ray_free(out.data);
    return made;
}

/* Bytes have the layout of a text. */
static Val bytes(void) {
    Buffer out = {0};
    for (int64_t i = limit >= 0 ? below(limit + 1) : below(4) ? below(8) : below(40); i > 0; i--) {
        char byte = (char)below(256);
        ray_buffer_add(&out, &byte, 1);
    }
    Val made = ray_text(out.data ? out.data : "", (int64_t)out.len);
    ray_free(out.data);
    return made;
}

/* Whether a variant of the union `t` has a field of type `t`. */
static bool holds(const RayType *t, const RayVariant *v) {
    for (int64_t i = 0; i < v->count; i++)
        if (v->fields[i].type == t) return true;
    return false;
}

/* Deep down, the first variant from `tag` that holds nothing ends the
 * recursion; failing that, the first that does not hold the union itself. */
static int64_t ending(const RayType *t, int64_t tag) {
    for (int pass = 0; pass < 2; pass++)
        for (int64_t i = 0; i < t->count; i++) {
            int64_t candidate = (tag + i) % t->count;
            const RayVariant *v = &t->variants[candidate];
            if (pass == 0 ? !v->count : !holds(t, v)) return candidate;
        }
    return tag;
}

static Val value(const RayType *t, int depth);

static Val plain(const RayType *t, int depth) {
    int64_t length = depth >= DEPTH ? 0 : below(limit >= 0 && limit < 4 ? limit + 1 : 5);
    switch (t->kind) {
    case K_INTEGER: return whole();
    case K_DECIMAL:
        if (limit >= 0) return ray_decimal((__int128)whole() * 1000000000000000000);
        return ray_decimal(below(8) ? (__int128)(below(2000001) - 1000000) * 1000000000000000 : 0);
    case K_BOOLEAN: return below(2);
    case K_FLOAT: {
        double x = limit >= 0 ? (double)whole() : below(8) ? (double)(below(2000001) - 1000000) / 1000.0 : 0.0;
        Val bits;
        memcpy(&bits, &x, 8);
        return bits;
    }
    case K_TEXT: return text();
    case K_BYTES: return bytes();
    case K_UNIT: return 0;
    case K_OPTIONAL: return depth >= DEPTH || !below(4) ? 0 : ray_box(value(t->a, depth + 1));
    case K_LIST: {
        Val list = ray_list_new(length);
        while (length--) ray_list_push(list, value(t->a, depth + 1));
        return list;
    }
    case K_MAP: {
        Val map = ray_map_new(t->a);
        while (length--) {
            Val key = value(t->a, depth + 1);
            ray_map_set(map, key, value(t->b, depth + 1), t);
        }
        return map;
    }
    case K_RECORD: {
        const RayVariant *record = &t->variants[0];
        Val made = ray_record(record->count);
        for (int64_t i = 0; i < record->count; i++)
            PTR(Record, made)->fields[i] = value(record->fields[i].type, depth + 1);
        return made;
    }
    case K_UNION: {
        int64_t tag = below(t->count);
        if (depth >= DEPTH) tag = ending(t, tag);
        const RayVariant *variant = &t->variants[tag];
        Union *made = ray_alloc(sizeof(Union) + (size_t)variant->count * sizeof(Val));
        made->rc = 1;
        made->tag = tag;
        for (int64_t i = 0; i < variant->count; i++) made->fields[i] = value(variant->fields[i].type, depth + 1);
        return VAL(made);
    }
    default: panic_for("no values can be generated for ", t->name);
    }
}

static Val value(const RayType *t, int depth) {
    if (depth > 4 * DEPTH) panic_for("cannot generate a value that ends for ", t->name);
    for (int i = 0; i < ATTEMPTS; i++) {
        Val made = plain(t, depth);
        if (ray_holds(made, t)) return made;
        ray_release(made, t);
    }
    panic_for("no generated value holds the condition of ", t->name);
}

void ray_sample_begin(void) {
    const char *seed = getenv("RAY_TEST_SEED");
    state = seed ? strtoull(seed, 0, 10) : 0;
    limit = -1;
    ray_sample_end();
}

/* Whether there is another case to run; a test stops at its first failure.
 * Each case puts its substitutes in place again. */
int64_t ray_sample_next(void) {
    if (ray_test_failed() || current >= CASES) return 0;
    current++;
    used.len = 0;
    ray_substitutes_reset();
    return 1;
}

Val ray_sample(const RayType *t, Val name) {
    Val made = value(t, 0);
    if (used.len) ray_buffer_str(&used, ", ");
    ray_buffer_add(&used, PTR(Text, name)->data, (size_t)PTR(Text, name)->len);
    ray_buffer_str(&used, " = ");
    if (t->kind == K_TEXT) {
        ray_buffer_quoted(&used, PTR(Text, made)->data, (size_t)PTR(Text, made)->len);
    } else {
        Val shown = ray_show(made, t);
        ray_buffer_add(&used, PTR(Text, shown)->data, (size_t)PTR(Text, shown)->len);
        ray_release(shown, &ray_type_text);
    }
    return made;
}

void ray_sample_end(void) {
    ray_free(used.data);
    used = (Buffer){0};
    current = 0;
}

/* The next run takes one case with values no larger than `size`. */
void ray_sample_small(int size, int attempt) {
    ray_sample_end();
    limit = size;
    state = (((uint64_t)size << 32) + (uint64_t)attempt + 1) * 0x9E3779B97F4A7C15ull;
    current = CASES - 1;
}

/* Puts back what described a case, as `ray_sample_used` gave it. */
void ray_sample_restore(const char *described) {
    ray_sample_end();
    ray_buffer_str(&used, described);
    current = -1;
}

/* What the failing case was, or null for a test without parameters. */
const char *ray_sample_used(char *out, size_t room) {
    if (!used.len) return 0;
    if (current < 0) snprintf(out, room, "%.*s", (int)used.len, used.data);
    else if (limit >= 0) snprintf(out, room, "smallest failing case found: %.*s", (int)used.len, used.data);
    else snprintf(out, room, "case %d with %.*s", current, (int)used.len, used.data);
    return out;
}
