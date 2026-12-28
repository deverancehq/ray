#include "rose.h"

#define L(v) PTR(List, v)

Val rose_list_new(int64_t capacity) {
    List *l = rose_alloc(sizeof(List));
    l->rc = 1;
    l->cap = capacity;
    if (capacity) l->items = rose_alloc((size_t)capacity * sizeof(Val));
    return VAL(l);
}

/* Takes ownership of `item`; the list must be unique. */
void rose_list_push(Val v, Val item) {
    List *l = L(v);
    if (l->len == l->cap) {
        l->cap = l->cap ? l->cap * 2 : 4;
        l->items = rose_realloc(l->items, (size_t)l->cap * sizeof(Val));
    }
    l->items[l->len++] = item;
}

/* Address of an existing element; indexing outside the list aborts. */
Val *rose_list_slot(Val v, int64_t index, const char *at) {
    if (index < 0 || index >= L(v)->len) rose_panic("index out of range", at);
    return &L(v)->items[index];
}

void rose_list_pop(Val v, const RoseType *t, const char *at) {
    if (!L(v)->len) rose_panic("`pop` on an empty list", at);
    rose_release(L(v)->items[--L(v)->len], t->a);
}

Val rose_list_get(Val v, int64_t index, const RoseType *t) {
    if (index < 0 || index >= L(v)->len) return 0;
    if (rose_heap(t->a)) rose_retain(L(v)->items[index]);
    return rose_box(L(v)->items[index]);
}

int64_t rose_list_contains(Val v, Val item, const RoseType *t) {
    for (int64_t i = 0; i < L(v)->len; i++)
        if (rose_equals(L(v)->items[i], item, t->a)) return 1;
    return 0;
}

Val rose_list_join(Val v, Val separator) {
    Buffer b = {0};
    for (int64_t i = 0; i < L(v)->len; i++) {
        if (i) rose_buffer_add(&b, PTR(Text, separator)->data, (size_t)PTR(Text, separator)->len);
        rose_buffer_add(&b, PTR(Text, L(v)->items[i])->data, (size_t)PTR(Text, L(v)->items[i])->len);
    }
    return rose_buffer_text(&b);
}

Val rose_range(int64_t start, int64_t end) {
    if (end > start && (uint64_t)end - (uint64_t)start > (1u << 28)) rose_panic("`range` is too large", "");
    Val out = rose_list_new(end > start ? end - start : 0);
    for (int64_t i = start; i < end; i++) rose_list_push(out, i);
    return out;
}

/* Numbers or texts, whichever the descriptor says. */
static int compare(Val a, Val b, int64_t kind) {
    if (kind == K_TEXT) return (int)rose_text_compare(a, b);
    if (kind == K_FLOAT) {
        double x, y;
        __builtin_memcpy(&x, &a, 8);
        __builtin_memcpy(&y, &b, 8);
        return (x > y) - (x < y);
    }
    return (a > b) - (a < b);
}

/* Stable merge sort of positions by their key. */
static void order(int64_t *at, int64_t *scratch, int64_t n, const Val *keys, int64_t kind) {
    if (n < 2) return;
    int64_t half = n / 2;
    order(at, scratch, half, keys, kind);
    order(at + half, scratch, n - half, keys, kind);
    int64_t i = 0, j = half, k = 0;
    while (i < half && j < n) scratch[k++] = compare(keys[at[j]], keys[at[i]], kind) < 0 ? at[j++] : at[i++];
    while (i < half) scratch[k++] = at[i++];
    while (j < n) scratch[k++] = at[j++];
    __builtin_memcpy(at, scratch, (size_t)n * sizeof *at);
}

static Val sorted(Val items, Val keys, const RoseType *list, int64_t kind) {
    int64_t n = L(items)->len;
    int64_t *at = rose_alloc((size_t)n * sizeof *at + 1), *scratch = rose_alloc((size_t)n * sizeof *at + 1);
    for (int64_t i = 0; i < n; i++) at[i] = i;
    order(at, scratch, n, L(keys)->items, kind);
    Val out = rose_list_new(n);
    for (int64_t i = 0; i < n; i++) {
        if (rose_heap(list->a)) rose_retain(L(items)->items[at[i]]);
        rose_list_push(out, L(items)->items[at[i]]);
    }
    rose_free(at);
    rose_free(scratch);
    return out;
}

Val rose_list_sort(Val items, const RoseType *t) { return sorted(items, items, t, t->a->kind); }

Val rose_list_sort_by(Val items, Val keys, const RoseType *t, const RoseType *keys_type) {
    return sorted(items, keys, t, keys_type->a->kind);
}
