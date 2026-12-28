/* Decodes untrusted JSON straight into a typed value. On failure every
 * partially built value is released and `message` says what was wrong. */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rose.h"

#define MAX_DEPTH 200

int rose_parse_decimal(const char *s, const char *stop, Val *out);

typedef struct { const char *at, *end; char message[200]; int depth; } Json;

static bool fail(Json *j, const char *what, const char *detail) {
    if (!j->message[0]) snprintf(j->message, sizeof j->message, "%s%s", what, detail);
    return false;
}

static void space(Json *j) {
    while (j->at < j->end && (*j->at == ' ' || *j->at == '\t' || *j->at == '\n' || *j->at == '\r')) j->at++;
}

static bool eat(Json *j, const char *word) {
    space(j);
    size_t n = strlen(word);
    if ((size_t)(j->end - j->at) < n || memcmp(j->at, word, n)) return false;
    j->at += n;
    return true;
}

static int hex(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

static bool code_unit(Json *j, unsigned *out) {
    *out = 0;
    for (int i = 0; i < 4; i++) {
        if (j->at >= j->end || hex(*j->at) < 0) return fail(j, "invalid \\u escape", "");
        *out = *out * 16 + (unsigned)hex(*j->at++);
    }
    return true;
}

static void utf8(Buffer *b, unsigned c) {
    char out[4];
    int n = 0;
    if (c < 0x80) out[n++] = (char)c;
    else if (c < 0x800) { out[n++] = (char)(0xC0 | c >> 6); out[n++] = (char)(0x80 | (c & 63)); }
    else if (c < 0x10000) { out[n++] = (char)(0xE0 | c >> 12); out[n++] = (char)(0x80 | ((c >> 6) & 63)); out[n++] = (char)(0x80 | (c & 63)); }
    else { out[n++] = (char)(0xF0 | c >> 18); out[n++] = (char)(0x80 | ((c >> 12) & 63)); out[n++] = (char)(0x80 | ((c >> 6) & 63)); out[n++] = (char)(0x80 | (c & 63)); }
    rose_buffer_add(b, out, (size_t)n);
}

static bool string_body(Json *j, Buffer *b) {
    if (!eat(j, "\"")) return fail(j, "expected a text", "");
    while (j->at < j->end) {
        char c = *j->at++;
        if (c == '"') return true;
        if ((unsigned char)c < 0x20) break;
        if (c != '\\') { rose_buffer_add(b, &c, 1); continue; }
        if (j->at >= j->end) break;
        char e = *j->at++;
        if (e == 'n') rose_buffer_str(b, "\n");
        else if (e == 't') rose_buffer_str(b, "\t");
        else if (e == 'r') rose_buffer_str(b, "\r");
        else if (e == 'b') rose_buffer_str(b, "\b");
        else if (e == 'f') rose_buffer_str(b, "\f");
        else if (e == '"' || e == '\\' || e == '/') rose_buffer_add(b, &e, 1);
        else if (e == 'u') {
            unsigned unit, low;
            if (!code_unit(j, &unit)) return false;
            if (unit >= 0xD800 && unit < 0xDC00) {
                if (j->end - j->at < 6 || j->at[0] != '\\' || j->at[1] != 'u') return fail(j, "incomplete surrogate pair", "");
                j->at += 2;
                if (!code_unit(j, &low)) return false;
                if (low < 0xDC00 || low > 0xDFFF) return fail(j, "invalid surrogate pair", "");
                unit = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
            }
            utf8(b, unit);
        } else return fail(j, "invalid escape", "");
    }
    return fail(j, "unterminated text", "");
}

static bool digit(char c) { return c >= '0' && c <= '9'; }

/* The grammar of JSON, no looser: `-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?`. */
static const char *number_end(const char *p, const char *end) {
    if (p < end && *p == '-') p++;
    if (p >= end || !digit(*p)) return 0;
    if (*p == '0') p++;
    else while (p < end && digit(*p)) p++;
    if (p < end && *p == '.') {
        if (++p >= end || !digit(*p)) return 0;
        while (p < end && digit(*p)) p++;
    }
    if (p < end && (*p == 'e' || *p == 'E')) {
        p++;
        if (p < end && (*p == '+' || *p == '-')) p++;
        if (p >= end || !digit(*p)) return 0;
        while (p < end && digit(*p)) p++;
    }
    return p;
}

static bool number(Json *j, const char **from, const char **to) {
    space(j);
    *from = j->at;
    const char *stop = number_end(j->at, j->end);
    if (!stop || (stop < j->end && (digit(*stop) || *stop == '.' || *stop == '+' || *stop == '-')))
        return fail(j, "expected a number", "");
    j->at = stop;
    *to = stop;
    return true;
}

/* Consumes any value; used for fields the type does not have. */
static bool skip(Json *j) {
    if (++j->depth > MAX_DEPTH) return fail(j, "JSON nested too deeply", "");
    space(j);
    bool ok = true;
    if (j->at < j->end && *j->at == '"') {
        Buffer b = {0};
        ok = string_body(j, &b);
        rose_free(b.data);
    } else if (eat(j, "[")) {
        if (!eat(j, "]")) {
            do ok = skip(j); while (ok && eat(j, ","));
            ok = ok && (eat(j, "]") || fail(j, "missing `]`", ""));
        }
    } else if (eat(j, "{")) {
        if (!eat(j, "}")) {
            do {
                Buffer b = {0};
                ok = string_body(j, &b) && (eat(j, ":") || fail(j, "missing `:`", "")) && skip(j);
                rose_free(b.data);
            } while (ok && eat(j, ","));
            ok = ok && (eat(j, "}") || fail(j, "missing `}`", ""));
        }
    } else if (!eat(j, "true") && !eat(j, "false") && !eat(j, "null")) {
        const char *a, *b;
        ok = number(j, &a, &b);
    }
    j->depth--;
    return ok;
}

static bool value(Json *j, const RoseType *t, Val *out);

/* Reads the object starting at `j->at` into the fields of `variant`. */
static bool fields(Json *j, const RoseVariant *variant, Val *out, bool *seen) {
    if (!eat(j, "{")) return fail(j, "expected an object for ", variant->name);
    if (!eat(j, "}")) {
        do {
            Buffer key = {0};
            if (!string_body(j, &key) || !(eat(j, ":") || fail(j, "missing `:`", ""))) { rose_free(key.data); return false; }
            int64_t i = 0;
            while (i < variant->count && !(key.data && !strcmp(key.data, variant->fields[i].name))) i++;
            rose_free(key.data);
            if (i == variant->count) { if (!skip(j)) return false; continue; }
            if (seen[i]) return fail(j, "duplicate field: ", variant->fields[i].name);
            if (!value(j, variant->fields[i].type, &out[i])) return false;
            seen[i] = true;
        } while (eat(j, ","));
        if (!eat(j, "}")) return fail(j, "missing `}`", "");
    }
    for (int64_t i = 0; i < variant->count; i++) {
        if (seen[i]) continue;
        if (variant->fields[i].fill) out[i] = variant->fields[i].fill();
        else if (variant->fields[i].type->kind != K_OPTIONAL) return fail(j, "missing field ", variant->fields[i].name);
    }
    return true;
}

static bool structure(Json *j, const RoseVariant *variant, Val *slots) {
    bool *seen = rose_alloc((size_t)variant->count + 1);
    bool ok = fields(j, variant, slots, seen);
    rose_free(seen);
    return ok;
}

/* The `kind` field picks the variant; it may appear anywhere in the object. */
static bool variant_of(Json *j, const RoseType *t, int64_t *tag) {
    Json probe = *j;
    if (!eat(&probe, "{")) return fail(j, "expected an object for ", t->name);
    while (!eat(&probe, "}")) {
        Buffer key = {0};
        bool ok = string_body(&probe, &key) && eat(&probe, ":");
        bool is_kind = ok && key.data && !strcmp(key.data, "kind");
        rose_free(key.data);
        if (!ok) break;
        if (is_kind) {
            Buffer name = {0};
            ok = string_body(&probe, &name);
            for (int64_t i = 0; ok && name.data && i < t->count; i++)
                if (!strcmp(name.data, t->variants[i].name)) { *tag = i; rose_free(name.data); return true; }
            rose_free(name.data);
            return fail(j, "unknown `kind` for ", t->name);
        }
        if (!skip(&probe)) break;
        eat(&probe, ",");
    }
    return fail(j, "missing `kind` in ", t->name);
}

static bool value(Json *j, const RoseType *t, Val *out) {
    if (++j->depth > MAX_DEPTH) return fail(j, "JSON nested too deeply", "");
    bool ok = false;
    switch (t->kind) {
    case K_UNIT: ok = eat(j, "null") || fail(j, "expected null", ""); break;
    case K_BOOLEAN:
        if (eat(j, "true")) { *out = 1; ok = true; }
        else if (eat(j, "false")) { *out = 0; ok = true; }
        else fail(j, "expected true or false", "");
        break;
    case K_INTEGER: case K_DECIMAL: case K_FLOAT: {
        const char *from, *to;
        if (!number(j, &from, &to)) break;
        char text[64];
        size_t n = (size_t)(to - from);
        if (n >= sizeof text) { fail(j, "number too long", ""); break; }
        memcpy(text, from, n);
        text[n] = 0;
        char *end = text;
        if (t->kind == K_DECIMAL) ok = rose_parse_decimal(text, text + n, out);
        else if (t->kind == K_INTEGER) {
            errno = 0;
            long long v = strtoll(text, &end, 10);
            ok = !errno && end == text + n;
            *out = v;
        } else {
            double d = strtod(text, &end);
            ok = end == text + n && __builtin_isfinite(d);
            memcpy(out, &d, 8);
        }
        if (!ok) fail(j, "invalid number for ", t->name);
        break;
    }
    case K_TEXT: {
        Buffer b = {0};
        ok = string_body(j, &b);
        if (ok) *out = rose_buffer_text(&b);
        else rose_free(b.data);
        break;
    }
    case K_LIST: {
        if (!eat(j, "[")) { fail(j, "expected a list", ""); break; }
        Val list = rose_list_new(0);
        ok = true;
        if (!eat(j, "]")) {
            do {
                Val item = 0;
                ok = value(j, t->a, &item);
                if (ok) rose_list_push(list, item);
            } while (ok && eat(j, ","));
            ok = ok && (eat(j, "]") || fail(j, "missing `]`", ""));
        }
        if (ok) *out = list;
        else rose_release(list, t);
        break;
    }
    case K_MAP: {
        if (t->b->kind == K_UNIT) { /* a set is an array */
            if (!eat(j, "[")) { fail(j, "expected an array", ""); break; }
            Val set = rose_map_new(t->a);
            ok = true;
            if (!eat(j, "]")) {
                do {
                    Val item = 0;
                    ok = value(j, t->a, &item);
                    if (ok) rose_map_set(set, item, 0, t);
                } while (ok && eat(j, ","));
                ok = ok && (eat(j, "]") || fail(j, "missing `]`", ""));
            }
            if (ok) *out = set;
            else rose_release(set, t);
            break;
        }
        if (t->a->kind != K_TEXT && t->a->kind != K_INTEGER) { fail(j, "only text and integer keys can be read", ""); break; }
        if (!eat(j, "{")) { fail(j, "expected an object", ""); break; }
        Val map = rose_map_new(t->a);
        ok = true;
        if (!eat(j, "}")) {
            do {
                Buffer key = {0};
                Val k = 0, v = 0;
                ok = string_body(j, &key) && (eat(j, ":") || fail(j, "missing `:`", ""));
                if (ok && t->a->kind != K_TEXT) {
                    char *end;
                    errno = 0;
                    k = key.data ? strtoll(key.data, &end, 10) : 0;
                    ok = (key.data && !errno && !*end && number_end(key.data, key.data + key.len) == key.data + key.len) ||
                         fail(j, "invalid numeric key", "");
                }
                ok = ok && value(j, t->b, &v);
                if (ok && t->a->kind == K_TEXT) k = rose_text(key.data ? key.data : "", (int64_t)key.len);
                rose_free(key.data);
                if (ok) rose_map_set(map, k, v, t);
            } while (ok && eat(j, ","));
            ok = ok && (eat(j, "}") || fail(j, "missing `}`", ""));
        }
        if (ok) *out = map;
        else rose_release(map, t);
        break;
    }
    case K_OPTIONAL: {
        if (eat(j, "null")) { *out = 0; ok = true; break; }
        Val inner = 0;
        ok = value(j, t->a, &inner);
        if (ok) *out = rose_box(inner);
        break;
    }
    case K_RECORD: {
        const RoseVariant *variant = &t->variants[0];
        Val record = rose_record(variant->count);
        ok = structure(j, variant, PTR(Record, record)->fields);
        if (ok) *out = record;
        else rose_release(record, t);
        break;
    }
    case K_UNION: {
        int64_t tag = 0;
        if (!variant_of(j, t, &tag)) break;
        const RoseVariant *variant = &t->variants[tag];
        Union *u = rose_alloc(sizeof(Union) + (size_t)variant->count * sizeof(Val));
        u->rc = 1;
        u->tag = tag;
        ok = structure(j, variant, u->fields);
        if (ok) *out = VAL(u);
        else rose_release(VAL(u), t);
        break;
    }
    }
    j->depth--;
    return ok;
}

Val rose_json_parse(Val body, const RoseType *t, Val *error) {
    Json j = { PTR(Text, body)->data, PTR(Text, body)->data + PTR(Text, body)->len, {0}, 0 };
    Val out = 0;
    bool ok = value(&j, t, &out);
    if (ok) {
        space(&j);
        if (j.at != j.end) {
            ok = fail(&j, "unexpected text after the JSON", "");
            rose_release(out, t);
        }
    }
    if (ok) return out;
    Val record = rose_record(1);
    PTR(Record, record)->fields[0] = rose_cstring(j.message);
    *error = record;
    return 0;
}
