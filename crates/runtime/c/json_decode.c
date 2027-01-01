/* Decodes untrusted JSON straight into a typed value. On failure every
 * partially built value is released and `message` says what was wrong. */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ray.h"

#define MAX_DEPTH 200

int ray_parse_decimal(const char *s, const char *stop, Val *out);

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
    ray_buffer_add(b, out, (size_t)n);
}

static bool string_body(Json *j, Buffer *b) {
    if (!eat(j, "\"")) return fail(j, "expected a text", "");
    while (j->at < j->end) {
        char c = *j->at++;
        if (c == '"') return true;
        if ((unsigned char)c < 0x20) break;
        if (c != '\\') { ray_buffer_add(b, &c, 1); continue; }
        if (j->at >= j->end) break;
        char e = *j->at++;
        if (e == 'n') ray_buffer_str(b, "\n");
        else if (e == 't') ray_buffer_str(b, "\t");
        else if (e == 'r') ray_buffer_str(b, "\r");
        else if (e == 'b') ray_buffer_str(b, "\b");
        else if (e == 'f') ray_buffer_str(b, "\f");
        else if (e == '"' || e == '\\' || e == '/') ray_buffer_add(b, &e, 1);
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

/* JSON may write an exponent, which `Decimal` takes only while it stays exact. */
static bool decimal(const char *text, size_t n, Val *out) {
    size_t mantissa = strcspn(text, "eE");
    if (mantissa == n) return ray_parse_decimal(text, text + n, out);
    __int128 value;
    if (!ray_decimal_read(text, mantissa, &value)) return false;
    long exponent = strtol(text + mantissa + 1, 0, 10);
    for (; exponent > 0 && value; exponent--)
        if (__builtin_mul_overflow(value, 10, &value)) return false;
    for (; exponent < 0 && value; exponent++) {
        if (value % 10) return false;
        value /= 10;
    }
    *out = ray_decimal(value);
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
        ray_free(b.data);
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
                ray_free(b.data);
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

static bool value(Json *j, const RayType *t, Val *out);

/* Reads the object starting at `j->at` into the fields of `variant`. */
static bool fields(Json *j, const RayVariant *variant, Val *out, bool *seen) {
    if (!eat(j, "{")) return fail(j, "expected an object for ", variant->name);
    if (!eat(j, "}")) {
        do {
            Buffer key = {0};
            if (!string_body(j, &key) || !(eat(j, ":") || fail(j, "missing `:`", ""))) { ray_free(key.data); return false; }
            int64_t i = 0;
            while (i < variant->count && !(key.data && !strcmp(key.data, variant->fields[i].name))) i++;
            ray_free(key.data);
            if (i == variant->count) { if (!skip(j)) return false; continue; }
            if (seen[i]) return fail(j, "duplicate field: ", variant->fields[i].name);
            if (!value(j, variant->fields[i].type, &out[i])) {
                char inner[sizeof j->message];
                memcpy(inner, j->message, sizeof inner);
                snprintf(j->message, sizeof j->message, "field `%s`: %s", variant->fields[i].name, inner);
                return false;
            }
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

static bool structure(Json *j, const RayVariant *variant, Val *slots) {
    bool *seen = ray_alloc((size_t)variant->count + 1);
    bool ok = fields(j, variant, slots, seen);
    ray_free(seen);
    return ok;
}

/* Without `kind`, the shape of what is written picks the variant. */
static bool shape_of(Json *j, const RayType *t, int64_t *tag) {
    space(j);
    char c = j->at < j->end ? *j->at : 0;
    int64_t kind = c == 'n' ? K_UNIT : c == 't' || c == 'f' ? K_BOOLEAN : c == '"' ? K_TEXT
                 : c == '[' ? K_LIST : c == '{' ? K_MAP : K_DECIMAL;
    for (int64_t i = 0; i < t->count; i++) {
        const RayVariant *v = &t->variants[i];
        if (v->count ? v->fields[0].type->kind == kind : kind == K_UNIT) { *tag = i; return true; }
    }
    return fail(j, "unexpected value for ", t->name);
}

static bool named(Json *j, const RayType *t, int64_t *tag) {
    Buffer name = {0};
    bool ok = string_body(j, &name);
    for (int64_t i = 0; ok && name.data && i < t->count; i++)
        if (!strcmp(name.data, t->variants[i].name)) { *tag = i; ray_free(name.data); return true; }
    ray_free(name.data);
    return fail(j, "unknown variant for ", t->name);
}

/* The `kind` field picks the variant; it may appear anywhere in the object. */
static bool variant_of(Json *j, const RayType *t, int64_t *tag) {
    Json probe = *j;
    if (!eat(&probe, "{")) return fail(j, "expected an object for ", t->name);
    while (!eat(&probe, "}")) {
        Buffer key = {0};
        bool ok = string_body(&probe, &key) && eat(&probe, ":");
        bool is_kind = ok && key.data && !strcmp(key.data, "kind");
        ray_free(key.data);
        if (!ok) break;
        if (is_kind) {
            Buffer name = {0};
            ok = string_body(&probe, &name);
            for (int64_t i = 0; ok && name.data && i < t->count; i++)
                if (!strcmp(name.data, t->variants[i].name)) { *tag = i; ray_free(name.data); return true; }
            ray_free(name.data);
            return fail(j, "unknown `kind` for ", t->name);
        }
        if (!skip(&probe)) break;
        eat(&probe, ",");
    }
    return fail(j, "missing `kind` in ", t->name);
}

static bool raw_value(Json *j, const RayType *t, Val *out) {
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
        if (t->kind == K_DECIMAL) ok = decimal(text, n, out);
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
        if (ok) *out = ray_buffer_text(&b);
        else ray_free(b.data);
        break;
    }
    case K_LIST: {
        if (!eat(j, "[")) { fail(j, "expected a list", ""); break; }
        Val list = ray_list_new(0);
        ok = true;
        if (!eat(j, "]")) {
            do {
                Val item = 0;
                ok = value(j, t->a, &item);
                if (ok) ray_list_push(list, item);
            } while (ok && eat(j, ","));
            ok = ok && (eat(j, "]") || fail(j, "missing `]`", ""));
        }
        if (ok) *out = list;
        else ray_release(list, t);
        break;
    }
    case K_MAP: {
        if (t->b->kind == K_UNIT) { /* a set is an array */
            if (!eat(j, "[")) { fail(j, "expected an array", ""); break; }
            Val set = ray_map_new(t->a);
            ok = true;
            if (!eat(j, "]")) {
                do {
                    Val item = 0;
                    ok = value(j, t->a, &item);
                    if (ok) ray_map_set(set, item, 0, t);
                } while (ok && eat(j, ","));
                ok = ok && (eat(j, "]") || fail(j, "missing `]`", ""));
            }
            if (ok) *out = set;
            else ray_release(set, t);
            break;
        }
        if (t->a->kind != K_TEXT && t->a->kind != K_INTEGER) { fail(j, "only text and integer keys can be read", ""); break; }
        if (!eat(j, "{")) { fail(j, "expected an object", ""); break; }
        Val map = ray_map_new(t->a);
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
                if (ok && t->a->kind == K_TEXT) k = ray_text(key.data ? key.data : "", (int64_t)key.len);
                ray_free(key.data);
                if (ok && !ray_holds(k, t->a)) {
                    ok = fail(j, "this key is not a ", t->a->name);
                    ray_release(k, t->a);
                    ray_release(v, t->b);
                }
                if (ok) ray_map_set(map, k, v, t);
            } while (ok && eat(j, ","));
            ok = ok && (eat(j, "}") || fail(j, "missing `}`", ""));
        }
        if (ok) *out = map;
        else ray_release(map, t);
        break;
    }
    case K_OPTIONAL: {
        if (eat(j, "null")) { *out = 0; ok = true; break; }
        Val inner = 0;
        ok = value(j, t->a, &inner);
        if (ok) *out = ray_box(inner);
        break;
    }
    case K_RECORD: {
        const RayVariant *variant = &t->variants[0];
        Val record = ray_record(variant->count);
        ok = structure(j, variant, PTR(Record, record)->fields);
        if (ok) *out = record;
        else ray_release(record, t);
        break;
    }
    case K_UNION: {
        int64_t tag = 0;
        bool bare = RAY_BARE(t);
        space(j);
        /* Its name alone, or the object with `kind` that it was written as before. */
        bool name = !bare && ray_names_only(t) && j->at < j->end && *j->at == '"';
        if (!(bare ? shape_of(j, t, &tag) : name ? named(j, t, &tag) : variant_of(j, t, &tag))) break;
        const RayVariant *variant = &t->variants[tag];
        Union *u = ray_alloc(sizeof(Union) + (size_t)variant->count * sizeof(Val));
        u->rc = 1;
        u->tag = tag;
        if (name) ok = true;
        else if (!bare) ok = structure(j, variant, u->fields);
        else if (variant->count) ok = value(j, variant->fields[0].type, &u->fields[0]);
        else ok = eat(j, "null") || fail(j, "expected null", "");
        if (ok) *out = VAL(u);
        else ray_release(VAL(u), t);
        break;
    }
    }
    j->depth--;
    return ok;
}

static bool value(Json *j, const RayType *t, Val *out) {
    if (!raw_value(j, t, out)) return false;
    if (ray_holds(*out, t)) return true;
    ray_release(*out, t);
    *out = 0; /* it may be a field of a record that is released next */
    return fail(j, "this value is not a ", t->name);
}

Val ray_json_parse(Val body, const RayType *t, Val *error) {
    Json j = { PTR(Text, body)->data, PTR(Text, body)->data + PTR(Text, body)->len, {0}, 0 };
    Val out = 0;
    bool ok = value(&j, t, &out);
    if (!ok) {
        /* What the type missed matters less than a text cut short. */
        Json whole = { PTR(Text, body)->data, j.end, {0}, 0 };
        if (!skip(&whole)) {
            space(&whole);
            if (whole.at == whole.end) snprintf(j.message, sizeof j.message, "invalid JSON: it ends too soon");
        }
    } else {
        space(&j);
        if (j.at != j.end) {
            ok = fail(&j, "unexpected text after the JSON", "");
            ray_release(out, t);
        }
    }
    if (ok) return out;
    Val record = ray_record(1);
    PTR(Record, record)->fields[0] = ray_cstring(j.message);
    *error = record;
    return 0;
}
