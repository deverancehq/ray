#include "rose.h"

static void encode(Buffer *b, Val v, const RoseType *t);

static void object_fields(Buffer *b, const Val *values, const RoseVariant *variant, bool first) {
    for (int64_t i = 0; i < variant->count; i++) {
        if (!first) rose_buffer_str(b, ",");
        first = false;
        rose_buffer_quoted(b, variant->fields[i].name, __builtin_strlen(variant->fields[i].name));
        rose_buffer_str(b, ":");
        encode(b, values[i], variant->fields[i].type);
    }
}

static void encode(Buffer *b, Val v, const RoseType *t) {
    if (t->kind == K_UNION && ROSE_WRAPS(&t->variants[PTR(Union, v)->tag])) {
        encode(b, PTR(Union, v)->fields[0], t->variants[PTR(Union, v)->tag].fields[0].type);
        return;
    }
    switch (t->kind) {
    case K_UNIT:
    case K_HANDLE:
    case K_FUNCTION: rose_buffer_str(b, "null"); break;
    case K_BYTES:
        rose_buffer_str(b, "\"");
        rose_buffer_hex(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len);
        rose_buffer_str(b, "\"");
        break;
    case K_TEXT: rose_buffer_quoted(b, PTR(Text, v)->data, (size_t)PTR(Text, v)->len); break;
    case K_FLOAT: {
        double d;
        __builtin_memcpy(&d, &v, 8);
        if (__builtin_isfinite(d)) rose_buffer_scalar(b, v, t->kind);
        else rose_buffer_str(b, "null");
        break;
    }
    case K_LIST:
        rose_buffer_str(b, "[");
        for (int64_t i = 0; i < PTR(List, v)->len; i++) {
            if (i) rose_buffer_str(b, ",");
            encode(b, PTR(List, v)->items[i], t->a);
        }
        rose_buffer_str(b, "]");
        break;
    case K_MAP:
        if (t->b->kind == K_UNIT) { /* a set is an array */
            rose_buffer_str(b, "[");
            for (int64_t i = 0, shown = 0; i < PTR(Map, v)->used; i++) {
                if (!rose_entry(PTR(Map, v), i)) continue;
                if (shown++) rose_buffer_str(b, ",");
                encode(b, PTR(Map, v)->keys[i], t->a);
            }
            rose_buffer_str(b, "]");
            break;
        }
        rose_buffer_str(b, "{");
        for (int64_t i = 0, shown = 0; i < PTR(Map, v)->used; i++) {
            if (!rose_entry(PTR(Map, v), i)) continue;
            if (shown++) rose_buffer_str(b, ",");
            Val key = PTR(Map, v)->keys[i];
            if (t->a->kind == K_TEXT) encode(b, key, t->a);
            else if (t->a->kind == K_INTEGER) { rose_buffer_str(b, "\""); rose_buffer_scalar(b, key, K_INTEGER); rose_buffer_str(b, "\""); }
            else { Val shown = rose_show(key, t->a); encode(b, shown, &rose_type_text); rose_release(shown, &rose_type_text); }
            rose_buffer_str(b, ":");
            encode(b, PTR(Map, v)->values[i], t->b);
        }
        rose_buffer_str(b, "}");
        break;
    case K_OPTIONAL:
        if (v) encode(b, PTR(Box, v)->value, t->a);
        else rose_buffer_str(b, "null");
        break;
    case K_RECORD:
        rose_buffer_str(b, "{");
        object_fields(b, PTR(Record, v)->fields, &t->variants[0], true);
        rose_buffer_str(b, "}");
        break;
    case K_UNION: {
        const RoseVariant *variant = &t->variants[PTR(Union, v)->tag];
        rose_buffer_str(b, "{\"kind\":");
        rose_buffer_quoted(b, variant->name, __builtin_strlen(variant->name));
        object_fields(b, PTR(Union, v)->fields, variant, false);
        rose_buffer_str(b, "}");
        break;
    }
    default: rose_buffer_scalar(b, v, t->kind);
    }
}

Val rose_json_encode(Val v, const RoseType *t) {
    Buffer b = {0};
    encode(&b, v, t);
    return rose_buffer_text(&b);
}
