/* Structural equality and display, driven by type descriptors. */
#include <string.h>
#include "ray.h"

static int64_t fields_equal(const Val *a, const Val *b, const RayVariant *variant) {
    for (int64_t i = 0; i < variant->count; i++)
        if (!ray_equals(a[i], b[i], variant->fields[i].type)) return 0;
    return 1;
}

/* Comparing with a literal is common: decided without looking at the type. */
int64_t ray_text_equals(Val a, Val b) {
    if (a == b) return 1;
    const Text *x = PTR(Text, a), *y = PTR(Text, b);
    /* Most different texts differ in the length or the first byte: the zero
     * that ends an empty one is compared too. */
    return x->len == y->len && x->data[0] == y->data[0] && !memcmp(x->data, y->data, (size_t)x->len);
}

int64_t ray_equals(Val a, Val b, const RayType *t) {
    switch (t->kind) {
    case K_FLOAT: { double x, y; memcpy(&x, &a, 8); memcpy(&y, &b, 8); return x == y; }
    case K_DECIMAL: return ray_decimal_value(a) == ray_decimal_value(b);
    case K_BYTES:
    case K_TEXT: return PTR(Text, a)->len == PTR(Text, b)->len && !memcmp(ray_data(PTR(Text, a)), ray_data(PTR(Text, b)), (size_t)PTR(Text, a)->len);
    case K_LIST: {
        List *x = PTR(List, a), *y = PTR(List, b);
        if (x->len != y->len) return 0;
        for (int64_t i = 0; i < x->len; i++)
            if (!ray_equals(x->items[i], y->items[i], t->a)) return 0;
        return 1;
    }
    case K_MAP: {
        Map *x = PTR(Map, a), *y = PTR(Map, b);
        if (x->len != y->len) return 0;
        for (int64_t i = 0; i < x->used; i++) {
            if (!ray_entry(x, i)) continue;
            int64_t j = ray_map_find(b, x->keys[i]);
            if (j < 0 || !ray_equals(x->values[i], y->values[j], t->b)) return 0;
        }
        return 1;
    }
    case K_OPTIONAL: return (!a || !b) ? a == b : ray_equals(PTR(Box, a)->value, PTR(Box, b)->value, t->a);
    case K_RECORD: return fields_equal(PTR(Record, a)->fields, PTR(Record, b)->fields, &t->variants[0]);
    case K_UNION: {
        Union *x = PTR(Union, a), *y = PTR(Union, b);
        return x->tag == y->tag && fields_equal(x->fields, y->fields, &t->variants[x->tag]);
    }
    default: return a == b;
    }
}

static void show(Buffer *b, Val v, const RayType *t, bool nested);

static void show_fields(Buffer *b, const Val *values, const RayVariant *variant) {
    ray_buffer_str(b, variant->name);
    if (!variant->count) return;
    ray_buffer_str(b, "(");
    for (int64_t i = 0; i < variant->count; i++) {
        if (i) ray_buffer_str(b, ", ");
        ray_buffer_str(b, variant->fields[i].name);
        ray_buffer_str(b, ": ");
        show(b, values[i], variant->fields[i].type, true);
    }
    ray_buffer_str(b, ")");
}

static void show(Buffer *b, Val v, const RayType *t, bool nested) {
    if (t->kind == K_UNION && RAY_WRAPS(&t->variants[PTR(Union, v)->tag])) {
        show(b, PTR(Union, v)->fields[0], t->variants[PTR(Union, v)->tag].fields[0].type, nested);
        return;
    }
    switch (t->kind) {
    case K_TEXT:
        if (nested) ray_buffer_quoted(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len);
        else ray_buffer_add(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len);
        break;
    case K_LIST:
        ray_buffer_str(b, "[");
        for (int64_t i = 0; i < PTR(List, v)->len; i++) {
            if (i) ray_buffer_str(b, ", ");
            show(b, PTR(List, v)->items[i], t->a, true);
        }
        ray_buffer_str(b, "]");
        break;
    case K_MAP:
        ray_buffer_str(b, "{");
        for (int64_t i = 0, shown = 0; i < PTR(Map, v)->used; i++) {
            if (!ray_entry(PTR(Map, v), i)) continue;
            if (shown++) ray_buffer_str(b, ", ");
            show(b, PTR(Map, v)->keys[i], t->a, true);
            if (t->b->kind == K_UNIT) continue; /* a set */
            ray_buffer_str(b, ": ");
            show(b, PTR(Map, v)->values[i], t->b, true);
        }
        ray_buffer_str(b, "}");
        break;
    case K_OPTIONAL:
        if (v) show(b, PTR(Box, v)->value, t->a, nested);
        else ray_buffer_str(b, "none");
        break;
    case K_RECORD: show_fields(b, PTR(Record, v)->fields, &t->variants[0]); break;
    case K_UNION: show_fields(b, PTR(Union, v)->fields, &t->variants[PTR(Union, v)->tag]); break;
    case K_FUNCTION: ray_buffer_str(b, "function"); break;
    case K_HANDLE: ray_buffer_str(b, t->name); break;
    case K_BYTES: {
        ray_buffer_str(b, "Bytes(");
        ray_buffer_hex(b, ray_data(PTR(Text, v)), (size_t)PTR(Text, v)->len);
        ray_buffer_str(b, ")");
        break;
    }
    default: ray_buffer_scalar(b, v, t->kind);
    }
}

Val ray_show(Val v, const RayType *t) {
    if (t->kind >= K_INTEGER && t->kind <= K_BOOLEAN) {
        char out[RAY_SCALAR];
        return ray_text(out, (int64_t)ray_format_scalar(out, v, t->kind));
    }
    Buffer b = {0};
    show(&b, v, t, false);
    return ray_buffer_text(&b);
}
