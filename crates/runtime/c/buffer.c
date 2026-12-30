#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ray.h"

void ray_buffer_add(Buffer *b, const char *s, size_t n) {
    if (b->len + n + 1 > b->cap) {
        b->cap = (b->len + n + 1) * 2;
        b->data = ray_realloc(b->data, b->cap);
    }
    memcpy(b->data + b->len, s, n);
    b->len += n;
    b->data[b->len] = 0;
}

void ray_buffer_str(Buffer *b, const char *s) { ray_buffer_add(b, s, strlen(s)); }

/* JSON string escaping, also used to show texts inside structures. */
void ray_buffer_quoted(Buffer *b, const char *s, size_t n) {
    ray_buffer_str(b, "\"");
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)s[i];
        char escaped[8];
        if (c == '"' || c == '\\') { escaped[0] = '\\'; escaped[1] = (char)c; ray_buffer_add(b, escaped, 2); }
        else if (c == '\n') ray_buffer_str(b, "\\n");
        else if (c == '\r') ray_buffer_str(b, "\\r");
        else if (c == '\t') ray_buffer_str(b, "\\t");
        else if (c < 0x20) { snprintf(escaped, sizeof escaped, "\\u%04x", c); ray_buffer_str(b, escaped); }
        else ray_buffer_add(b, s + i, 1);
    }
    ray_buffer_str(b, "\"");
}

/* Writes a number or boolean and returns its length. */
size_t ray_format_scalar(char *out, Val v, int64_t kind) {
    if (kind == K_INTEGER) {
        char digits[24];
        uint64_t magnitude = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
        size_t n = 0, length = 0;
        do digits[n++] = (char)('0' + magnitude % 10);
        while (magnitude /= 10);
        if (v < 0) out[length++] = '-';
        while (n) out[length++] = digits[--n];
        out[length] = 0;
    } else if (kind == K_BOOLEAN) {
        snprintf(out, RAY_SCALAR, "%s", v ? "true" : "false");
    } else if (kind == K_DECIMAL) {
        uint64_t magnitude = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
        int n = snprintf(out, RAY_SCALAR, "%s%llu.%06llu", v < 0 ? "-" : "",
                         (unsigned long long)(magnitude / DECIMAL_SCALE), (unsigned long long)(magnitude % DECIMAL_SCALE));
        while (out[n - 1] == '0') out[--n] = 0;
        if (out[n - 1] == '.') out[--n] = 0;
    } else if (kind == K_FLOAT) {
        double d;
        memcpy(&d, &v, sizeof d);
        /* Shortest form that reads back as the same number. */
        for (int precision = 15; precision <= 17; precision++) {
            snprintf(out, RAY_SCALAR, "%.*g", precision, d);
            if (strtod(out, 0) == d) break;
        }
    } else {
        out[0] = 0;
    }
    return strlen(out);
}

void ray_buffer_scalar(Buffer *b, Val v, int64_t kind) {
    char out[RAY_SCALAR];
    ray_buffer_add(b, out, ray_format_scalar(out, v, kind));
}

Val ray_buffer_text(Buffer *b) {
    Val out = ray_text(b->data ? b->data : "", (int64_t)b->len);
    ray_free(b->data);
    *b = (Buffer){0};
    return out;
}

void ray_buffer_hex(Buffer *b, const char *s, size_t n) {
    static const char digits[] = "0123456789abcdef";
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)s[i];
        char pair[2] = { digits[c >> 4], digits[c & 15] };
        ray_buffer_add(b, pair, 2);
    }
}
