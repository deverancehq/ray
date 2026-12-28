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
    if (index < 0 || index >= L(v)->len) rose_panic("índice fuera de la lista", at);
    return &L(v)->items[index];
}

void rose_list_pop(Val v, const RoseType *t, const char *at) {
    if (!L(v)->len) rose_panic("`pop` en una lista vacía", at);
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
    if (end > start && (uint64_t)end - (uint64_t)start > (1u << 28)) rose_panic("`range` demasiado grande", "");
    Val out = rose_list_new(end > start ? end - start : 0);
    for (int64_t i = start; i < end; i++) rose_list_push(out, i);
    return out;
}
