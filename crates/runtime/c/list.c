#include "ray.h"

#define L(v) PTR(List, v)

Val ray_list_new(int64_t capacity) {
    List *l = ray_alloc(sizeof(List));
    l->rc = 1;
    l->cap = capacity;
    if (capacity) l->items = ray_alloc((size_t)capacity * sizeof(Val));
    return VAL(l);
}

/* Takes ownership of `item`; the list must be unique. */
void ray_list_push(Val v, Val item) {
    List *l = L(v);
    if (l->len == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 4;
        l->items = ray_realloc(l->items, (size_t)l->cap * sizeof(Val));
    }
    l->items[l->len++] = item;
}

/* Address of an existing element; indexing outside the list aborts. */
Val *ray_list_slot(Val v, int64_t index, const char *at) {
    if (index < 0 || index >= L(v)->len) ray_panic("index out of range", at);
    return &L(v)->items[index];
}

/* The last item as an optional; the list gives up its reference. */
Val ray_list_pop(Val v, const RayType *t) {
    if (!L(v)->len) return 0;
    return ray_box(L(v)->items[--L(v)->len]);
}

Val ray_list_get(Val v, int64_t index, const RayType *t) {
    if (index < 0 || index >= L(v)->len) return 0;
    if (ray_heap(t->a)) ray_retain(L(v)->items[index]);
    return ray_box(L(v)->items[index]);
}

int64_t ray_list_contains(Val v, Val item, const RayType *t) {
    if (t->a->kind == K_TEXT) {
        for (int64_t i = 0; i < L(v)->len; i++)
            if (ray_text_equals(L(v)->items[i], item)) return 1;
        return 0;
    }
    for (int64_t i = 0; i < L(v)->len; i++)
        if (ray_equals(L(v)->items[i], item, t->a)) return 1;
    return 0;
}

Val ray_list_join(Val v, Val separator) {
    Buffer b = {0};
    for (int64_t i = 0; i < L(v)->len; i++) {
        if (i) ray_buffer_add(&b, PTR(Text, separator)->data, (size_t)PTR(Text, separator)->len);
        ray_buffer_add(&b, PTR(Text, L(v)->items[i])->data, (size_t)PTR(Text, L(v)->items[i])->len);
    }
    return ray_buffer_text(&b);
}

Val ray_range(int64_t start, int64_t end) {
    if (end > start && (uint64_t)end - (uint64_t)start > (1u << 28)) ray_panic("`range` is too large", "");
    Val out = ray_list_new(end > start ? end - start : 0);
    for (int64_t i = start; i < end; i++) ray_list_push(out, i);
    return out;
}

/* Maps a number to an unsigned integer with the same order. */
static uint64_t ordinal(Val v, int64_t kind) {
    if (kind == K_FLOAT && v < 0) return ~(uint64_t)v; /* negative doubles sort backwards */
    return (uint64_t)v ^ (1ull << 63);
}

static Val number(uint64_t key, int64_t kind) {
    if (kind == K_FLOAT && !(key >> 63)) return (Val)~key;
    return (Val)(key ^ (1ull << 63));
}

/* Stable radix sort of `keys`, skipping the bytes they all share. `at`, when
 * given, moves along with them. `n` is at least one. */
static void radix(uint64_t *keys, int64_t *at, int64_t n) {
    uint64_t *from = keys, *to = ray_alloc((size_t)n * sizeof *to), *spare = to;
    int64_t *at_from = at, *at_to = at ? ray_alloc((size_t)n * sizeof *at_to) : 0, *at_spare = at_to;
    for (int shift = 0; shift < 64; shift += 8) {
        int64_t count[256] = {0};
        for (int64_t i = 0; i < n; i++) count[(from[i] >> shift) & 255]++;
        if (count[(from[0] >> shift) & 255] == n) continue;
        for (int64_t i = 0, sum = 0; i < 256; i++) {
            int64_t here = count[i];
            count[i] = sum;
            sum += here;
        }
        for (int64_t i = 0; i < n; i++) {
            int64_t slot = count[(from[i] >> shift) & 255]++;
            to[slot] = from[i];
            if (at) at_to[slot] = at_from[i];
        }
        uint64_t *swap = from;
        from = to;
        to = swap;
        int64_t *at_swap = at_from;
        at_from = at_to;
        at_to = at_swap;
    }
    if (from != keys) {
        __builtin_memcpy(keys, from, (size_t)n * sizeof *keys);
        if (at) __builtin_memcpy(at, at_from, (size_t)n * sizeof *at);
    }
    ray_free(spare);
    ray_free(at_spare);
}

/* Stable merge sort of positions by their text. */
static void merge(int64_t *at, int64_t *scratch, int64_t n, const Val *keys, int64_t (*compare)(Val, Val)) {
    if (n < 2) return;
    int64_t half = n / 2;
    merge(at, scratch, half, keys, compare);
    merge(at + half, scratch, n - half, keys, compare);
    int64_t i = 0, j = half, k = 0;
    while (i < half && j < n) scratch[k++] = compare(keys[at[j]], keys[at[i]]) < 0 ? at[j++] : at[i++];
    while (i < half) scratch[k++] = at[i++];
    while (j < n) scratch[k++] = at[j++];
    __builtin_memcpy(at, scratch, (size_t)n * sizeof *at);
}

/* A new list with the items in the order of their positions in `at`. */
static Val arranged(Val items, const int64_t *at, const RayType *list) {
    int64_t n = L(items)->len;
    Val out = ray_list_new(n);
    for (int64_t i = 0; i < n; i++) {
        Val item = L(items)->items[at[i]];
        if (ray_heap(list->a)) ray_retain(item);
        ray_list_push(out, item);
    }
    return out;
}

static Val sorted(Val items, Val keys, const RayType *list, int64_t kind) {
    int64_t n = L(items)->len;
    if (!n) return ray_list_new(0);
    int64_t *at = ray_alloc((size_t)n * sizeof *at);
    for (int64_t i = 0; i < n; i++) at[i] = i;
    if (kind == K_TEXT || kind == K_DECIMAL) {
        int64_t *scratch = ray_alloc((size_t)n * sizeof *scratch);
        merge(at, scratch, n, L(keys)->items, kind == K_TEXT ? ray_text_compare : ray_decimal_compare);
        ray_free(scratch);
    } else {
        uint64_t *numbers = ray_alloc((size_t)n * sizeof *numbers);
        for (int64_t i = 0; i < n; i++) numbers[i] = ordinal(L(keys)->items[i], kind);
        radix(numbers, at, n);
        ray_free(numbers);
    }
    Val out = arranged(items, at, list);
    ray_free(at);
    return out;
}

/* Numbers sorted by themselves need no positions: the keys are the result. */
Val ray_list_sort(Val items, const RayType *t) {
    int64_t kind = t->a->kind, n = L(items)->len;
    if (kind == K_TEXT || kind == K_DECIMAL || !n) return sorted(items, items, t, kind);
    Val out = ray_list_new(n);
    uint64_t *numbers = (uint64_t *)L(out)->items;
    for (int64_t i = 0; i < n; i++) numbers[i] = ordinal(L(items)->items[i], kind);
    radix(numbers, 0, n);
    for (int64_t i = 0; i < n; i++) L(out)->items[i] = number(numbers[i], kind);
    L(out)->len = n;
    return out;
}

Val ray_list_sort_by(Val items, Val keys, const RayType *t, const RayType *keys_type) {
    return sorted(items, keys, t, keys_type->a->kind);
}
