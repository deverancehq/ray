#include "ray.h"

static void encode(Buffer *b, Val v, const RayType *t);

static void object_fields(Buffer *b, const Val *values, const RayVariant *variant, bool first) {
    for (int64_t i = 0; i < variant->count; i++) {
        if (!first) ray_buffer_str(b, ",");
        first = false;
        ray_buffer_quoted(b, variant->fields[i].name, __builtin_strlen(variant->fields[i].name));
        ray_buffer_str(b, ":");
        encode(b, values[i], variant->fields[i].type);
    }
}

static void encode(Buffer *b, Val v, const RayType *t) {
    if (t->kind == K_UNION && RAY_WRAPS(&t->variants[PTR(Union, v)->tag])) {
        encode(b, PTR(Union, v)->fields[0], t->variants[PTR(Union, v)->tag].fields[0].type);
        return;
    }
    switch (t->kind) {
    case K_UNIT:
    case K_HANDLE:
    case K_FUNCTION: ray_buffer_str(b, "null"); break;
    case K_BYTES:
        ray_buffer_str(b, "\"");
        ray_buffer_hex(b, ray_data(PTR(Text, v)), (size_t)PTR(Text, v)->len);
        ray_buffer_str(b, "\"");
        break;
    case K_TEXT: ray_buffer_quoted(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len); break;
    case K_FLOAT: {
        double d;
        __builtin_memcpy(&d, &v, 8);
        if (__builtin_isfinite(d)) ray_buffer_scalar(b, v, t->kind);
        else ray_buffer_str(b, "null");
        break;
    }
    case K_LIST:
        ray_buffer_str(b, "[");
        for (int64_t i = 0; i < PTR(List, v)->len; i++) {
            if (i) ray_buffer_str(b, ",");
            encode(b, PTR(List, v)->items[i], t->a);
        }
        ray_buffer_str(b, "]");
        break;
    case K_MAP:
        if (t->b->kind == K_UNIT) { /* a set is an array */
            ray_buffer_str(b, "[");
            for (int64_t i = 0, shown = 0; i < PTR(Map, v)->used; i++) {
                if (!ray_entry(PTR(Map, v), i)) continue;
                if (shown++) ray_buffer_str(b, ",");
                encode(b, PTR(Map, v)->keys[i], t->a);
            }
            ray_buffer_str(b, "]");
            break;
        }
        ray_buffer_str(b, "{");
        for (int64_t i = 0, shown = 0; i < PTR(Map, v)->used; i++) {
            if (!ray_entry(PTR(Map, v), i)) continue;
            if (shown++) ray_buffer_str(b, ",");
            Val key = PTR(Map, v)->keys[i];
            if (t->a->kind == K_TEXT) encode(b, key, t->a);
            else if (t->a->kind == K_INTEGER) { ray_buffer_str(b, "\""); ray_buffer_scalar(b, key, K_INTEGER); ray_buffer_str(b, "\""); }
            else { Val shown = ray_show(key, t->a); encode(b, shown, &ray_type_text); ray_release(shown, &ray_type_text); }
            ray_buffer_str(b, ":");
            encode(b, PTR(Map, v)->values[i], t->b);
        }
        ray_buffer_str(b, "}");
        break;
    case K_OPTIONAL:
        if (v) encode(b, PTR(Box, v)->value, t->a);
        else ray_buffer_str(b, "null");
        break;
    case K_RECORD:
        ray_buffer_str(b, "{");
        object_fields(b, PTR(Record, v)->fields, &t->variants[0], true);
        ray_buffer_str(b, "}");
        break;
    case K_UNION: {
        const RayVariant *variant = &t->variants[PTR(Union, v)->tag];
        if (RAY_BARE(t)) { ray_buffer_str(b, "null"); break; }
        if (ray_names_only(t)) { ray_buffer_quoted(b, variant->name, __builtin_strlen(variant->name)); break; }
        ray_buffer_str(b, "{\"kind\":");
        ray_buffer_quoted(b, variant->name, __builtin_strlen(variant->name));
        object_fields(b, PTR(Union, v)->fields, variant, false);
        ray_buffer_str(b, "}");
        break;
    }
    default: ray_buffer_scalar(b, v, t->kind);
    }
}

Val ray_json_encode(Val v, const RayType *t) {
    Buffer b = {0};
    encode(&b, v, t);
    return ray_buffer_text(&b);
}
