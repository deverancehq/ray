/* Structural equality and display, driven by type descriptors. */
#include <string.h>
#include "rose.h"

static int64_t fields_equal(const Val *a, const Val *b, const RoseVariant *variant) {
    for (int64_t i = 0; i < variant->count; i++)
        if (!rose_equals(a[i], b[i], variant->fields[i].type)) return 0;
    return 1;
}

/* Comparing with a literal is common: decided without looking at the type. */
int64_t rose_text_equals(Val a, Val b) {
    if (a == b) return 1;
    const Text *x = PTR(Text, a), *y = PTR(Text, b);
    /* Most different texts differ in the length or the first byte: the zero
     * that ends an empty one is compared too. */
    return x->len == y->len && x->data[0] == y->data[0] && !memcmp(x->data, y->data, (size_t)x->len);
}

int64_t rose_equals(Val a, Val b, const RoseType *t) {
    switch (t->kind) {
    case K_FLOAT: { double x, y; memcpy(&x, &a, 8); memcpy(&y, &b, 8); return x == y; }
    case K_BYTES:
    case K_TEXT: return PTR(Text, a)->len == PTR(Text, b)->len && !memcmp(PTR(Text, a)->data, PTR(Text, b)->data, (size_t)PTR(Text, a)->len);
    case K_LIST: {
        List *x = PTR(List, a), *y = PTR(List, b);
        if (x->len != y->len) return 0;
        for (int64_t i = 0; i < x->len; i++)
            if (!rose_equals(x->items[i], y->items[i], t->a)) return 0;
        return 1;
    }
    case K_MAP: {
        Map *x = PTR(Map, a), *y = PTR(Map, b);
        if (x->len != y->len) return 0;
        for (int64_t i = 0; i < x->used; i++) {
            if (!rose_entry(x, i)) continue;
            int64_t j = rose_map_find(b, x->keys[i]);
            if (j < 0 || !rose_equals(x->values[i], y->values[j], t->b)) return 0;
        }
        return 1;
    }
    case K_OPTIONAL: return (!a || !b) ? a == b : rose_equals(PTR(Box, a)->value, PTR(Box, b)->value, t->a);
    case K_RECORD: return fields_equal(PTR(Record, a)->fields, PTR(Record, b)->fields, &t->variants[0]);
    case K_UNION: {
        Union *x = PTR(Union, a), *y = PTR(Union, b);
        return x->tag == y->tag && fields_equal(x->fields, y->fields, &t->variants[x->tag]);
    }
    default: return a == b;
    }
}

static void show(Buffer *b, Val v, const RoseType *t, bool nested);

static void show_fields(Buffer *b, const Val *values, const RoseVariant *variant) {
    rose_buffer_str(b, variant->name);
    if (!variant->count) return;
    rose_buffer_str(b, "(");
    for (int64_t i = 0; i < variant->count; i++) {
        if (i) rose_buffer_str(b, ", ");
        rose_buffer_str(b, variant->fields[i].name);
        rose_buffer_str(b, ": ");
        show(b, values[i], variant->fields[i].type, true);
    }
    rose_buffer_str(b, ")");
}

static void show(Buffer *b, Val v, const RoseType *t, bool nested) {
    if (t->kind == K_UNION && ROSE_WRAPS(&t->variants[PTR(Union, v)->tag])) {
        show(b, PTR(Union, v)->fields[0], t->variants[PTR(Union, v)->tag].fields[0].type, nested);
        return;
    }
    switch (t->kind) {
    case K_TEXT:
        if (nested) rose_buffer_quoted(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len);
        else rose_buffer_add(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len);
        break;
    case K_LIST:
        rose_buffer_str(b, "[");
        for (int64_t i = 0; i < PTR(List, v)->len; i++) {
            if (i) rose_buffer_str(b, ", ");
            show(b, PTR(List, v)->items[i], t->a, true);
        }
        rose_buffer_str(b, "]");
        break;
    case K_MAP:
        rose_buffer_str(b, "{");
        for (int64_t i = 0, shown = 0; i < PTR(Map, v)->used; i++) {
            if (!rose_entry(PTR(Map, v), i)) continue;
            if (shown++) rose_buffer_str(b, ", ");
            show(b, PTR(Map, v)->keys[i], t->a, true);
            if (t->b->kind == K_UNIT) continue; /* a set */
            rose_buffer_str(b, ": ");
            show(b, PTR(Map, v)->values[i], t->b, true);
        }
        rose_buffer_str(b, "}");
        break;
    case K_OPTIONAL:
        if (v) show(b, PTR(Box, v)->value, t->a, nested);
        else rose_buffer_str(b, "none");
        break;
    case K_RECORD: show_fields(b, PTR(Record, v)->fields, &t->variants[0]); break;
    case K_UNION: show_fields(b, PTR(Union, v)->fields, &t->variants[PTR(Union, v)->tag]); break;
    case K_FUNCTION: rose_buffer_str(b, "function"); break;
    case K_HANDLE: rose_buffer_str(b, t->name); break;
    case K_BYTES: {
        rose_buffer_str(b, "Bytes(");
        rose_buffer_hex(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len);
        rose_buffer_str(b, ")");
        break;
    }
    default: rose_buffer_scalar(b, v, t->kind);
    }
}

Val rose_show(Val v, const RoseType *t) {
    if (t->kind >= K_INTEGER && t->kind <= K_BOOLEAN) {
        char out[ROSE_SCALAR];
        return rose_text(out, (int64_t)rose_format_scalar(out, v, t->kind));
    }
    Buffer b = {0};
    show(&b, v, t, false);
    return rose_buffer_text(&b);
}
