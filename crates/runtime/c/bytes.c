/* The `bytes` library. Bytes share the layout of texts but hold anything.
 * Arguments are borrowed. */
#include <string.h>
#include "ray.h"

#define B(v) PTR(Text, v)

Val ray_bytes_of(Val text) { return ray_text(B(text)->data, B(text)->len); }

Val ray_bytes_fromList(Val values) {
    const List *list = PTR(List, values);
    Val out = ray_text("", 0);
    Buffer b = {0};
    for (int64_t i = 0; i < list->len; i++) {
        if (list->items[i] < 0 || list->items[i] > 255) {
            ray_free(b.data);
            ray_release(out, &ray_type_text);
            return 0;
        }
        char c = (char)list->items[i];
        ray_buffer_add(&b, &c, 1);
    }
    ray_release(out, &ray_type_text);
    return ray_box(ray_buffer_text(&b));
}

static int digit(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

Val ray_bytes_fromHex(Val text) {
    const Text *t = B(text);
    if (t->len % 2) return 0;
    Buffer b = {0};
    for (int64_t i = 0; i < t->len; i += 2) {
        int high = digit(t->data[i]), low = digit(t->data[i + 1]);
        if (high < 0 || low < 0) {
            ray_free(b.data);
            return 0;
        }
        char c = (char)(high * 16 + low);
        ray_buffer_add(&b, &c, 1);
    }
    return ray_box(ray_buffer_text(&b));
}

Val ray_bytes_toHex(Val data) {
    Buffer b = {0};
    ray_buffer_hex(&b, ray_data(B(data)), (size_t)B(data)->len);
    return ray_buffer_text(&b);
}

/* Rejects truncated, overlong and surrogate sequences. */
bool ray_utf8(const char *bytes, int64_t n) {
    const unsigned char *s = (const unsigned char *)bytes;
    for (int64_t i = 0; i < n;) {
        unsigned char c = s[i];
        int extra;
        uint32_t point, lowest;
        if (c < 0x80) { i++; continue; }
        if ((c & 0xE0) == 0xC0) { extra = 1; point = c & 0x1F; lowest = 0x80; }
        else if ((c & 0xF0) == 0xE0) { extra = 2; point = c & 0x0F; lowest = 0x800; }
        else if ((c & 0xF8) == 0xF0) { extra = 3; point = c & 0x07; lowest = 0x10000; }
        else return false;
        if (i + extra >= n) return false;
        for (int k = 1; k <= extra; k++) {
            if ((s[i + k] & 0xC0) != 0x80) return false;
            point = point << 6 | (s[i + k] & 0x3F);
        }
        if (point < lowest || point > 0x10FFFF || (point >= 0xD800 && point < 0xE000)) return false;
        i += extra + 1;
    }
    return true;
}

Val ray_bytes_toText(Val data) {
    if (!ray_utf8(ray_data(B(data)), B(data)->len)) return 0;
    return ray_box(ray_text(ray_data(B(data)), B(data)->len));
}

int64_t ray_bytes_length(Val data) { return B(data)->len; }

Val ray_bytes_at(Val data, int64_t position) {
    if (position < 0 || position >= B(data)->len) return 0;
    return ray_box((unsigned char)ray_data(B(data))[position]);
}

Val ray_bytes_slice(Val data, int64_t from, int64_t to) {
    if (from < 0) from = 0;
    if (to > B(data)->len) to = B(data)->len;
    if (to <= from) return ray_text("", 0);
    return ray_text(ray_data(B(data)) + from, to - from);
}

Val ray_bytes_join(Val first, Val second) {
    Buffer b = {0};
    ray_buffer_add(&b, ray_data(B(first)), (size_t)B(first)->len);
    ray_buffer_add(&b, ray_data(B(second)), (size_t)B(second)->len);
    return ray_buffer_text(&b);
}

/* Buffers. Everything here takes the place of the call, to name it in a panic. */

_Static_assert(__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__, "buffers are little-endian");

Val ray_bytes_zeroed(int64_t size, const char *at) {
    if (size < 0 || size > (int64_t)1 << 40) ray_panic("this is not a size for bytes", at);
    Text *t = ray_alloc(sizeof(Text) + (size_t)size + 1);
    *t = (Text){ 1, size, -1, 0 };
    memset(t->data, 0, (size_t)size + 1);
    return VAL(t);
}

static const char *reading(Val data, int64_t offset, int64_t width, const char *at) {
    if (offset < 0 || offset > B(data)->len - width) ray_panic("offset out of range", at);
    return ray_data(B(data)) + offset;
}

/* `slot` is the caller's variable: it gets its own copy if the bytes are shared. */
static char *writing(Val slot, int64_t from, int64_t to, const char *at) {
    static const RayType type = { K_BYTES, "Bytes", 0, 0, 0, 0 };
    Val *variable = (Val *)(intptr_t)slot;
    if (from < 0 || to < from || to > B(*variable)->len) ray_panic("offset out of range", at);
    ray_unique(variable, &type);
    return ray_data(B(*variable)) + from;
}

static void put(Val slot, int64_t offset, const void *value, int64_t width, const char *at) {
    /* `offset + width` must not overflow into range. */
    if (offset > INT64_MAX - width) ray_panic("offset out of range", at);
    memcpy(writing(slot, offset, offset + width, at), value, (size_t)width);
}

#define INTEGER(name, type, lowest, highest)                                           \
    Val ray_bytes_read##name(Val data, int64_t offset, const char *at) {               \
        type v;                                                                        \
        memcpy(&v, reading(data, offset, sizeof v, at), sizeof v);                     \
        return (int64_t)v;                                                             \
    }                                                                                  \
    Val ray_bytes_write##name(Val slot, int64_t offset, int64_t value, const char *at) { \
        if (value < (lowest) || value > (highest)) ray_panic("the value does not fit", at); \
        type v = (type)value;                                                          \
        put(slot, offset, &v, sizeof v, at);                                           \
        return 0;                                                                      \
    }

INTEGER(Unsigned8, uint8_t, 0, UINT8_MAX)
INTEGER(Unsigned16, uint16_t, 0, UINT16_MAX)
INTEGER(Unsigned32, uint32_t, 0, UINT32_MAX)
INTEGER(Signed8, int8_t, INT8_MIN, INT8_MAX)
INTEGER(Signed16, int16_t, INT16_MIN, INT16_MAX)
INTEGER(Signed32, int32_t, INT32_MIN, INT32_MAX)
INTEGER(Signed64, int64_t, INT64_MIN, INT64_MAX)

Val ray_bytes_readUnsigned64(Val data, int64_t offset, const char *at) {
    int64_t v;
    memcpy(&v, reading(data, offset, sizeof v, at), sizeof v);
    if (v < 0) ray_panic("the number does not fit an Integer", at);
    return v;
}

Val ray_bytes_writeUnsigned64(Val slot, int64_t offset, int64_t value, const char *at) {
    if (value < 0) ray_panic("the value does not fit", at);
    put(slot, offset, &value, sizeof value, at);
    return 0;
}

/* A Float travels as the bits of a double. */
Val ray_bytes_readFloat32(Val data, int64_t offset, const char *at) {
    float narrow;
    memcpy(&narrow, reading(data, offset, sizeof narrow, at), sizeof narrow);
    double wide = narrow;
    Val out;
    memcpy(&out, &wide, sizeof out);
    return out;
}

Val ray_bytes_writeFloat32(Val slot, int64_t offset, Val value, const char *at) {
    double wide;
    memcpy(&wide, &value, sizeof wide);
    float narrow = (float)wide;
    put(slot, offset, &narrow, sizeof narrow, at);
    return 0;
}

Val ray_bytes_readFloat64(Val data, int64_t offset, const char *at) {
    Val v;
    memcpy(&v, reading(data, offset, sizeof v, at), sizeof v);
    return v;
}

Val ray_bytes_writeFloat64(Val slot, int64_t offset, Val value, const char *at) {
    put(slot, offset, &value, sizeof value, at);
    return 0;
}

Val ray_bytes_fill(Val slot, int64_t from, int64_t to, int64_t value, const char *at) {
    if (value < 0 || value > UINT8_MAX) ray_panic("the value does not fit", at);
    char *out = writing(slot, from, to, at);
    memset(out, (int)value, (size_t)(to - from));
    return 0;
}

Val ray_bytes_fillUnsigned32(Val slot, int64_t from, int64_t to, int64_t value, const char *at) {
    if (value < 0 || value > UINT32_MAX) ray_panic("the value does not fit", at);
    char *restrict out = writing(slot, from, to, at);
    if ((to - from) % 4) ray_panic("the range is not a multiple of 4 bytes", at);
    uint32_t word = (uint32_t)value;
    for (int64_t i = 0, count = (to - from) / 4; i < count; i++) memcpy(out + 4 * i, &word, 4);
    return 0;
}

Val ray_bytes_copyFrom(Val slot, Val source, int64_t from, int64_t to, int64_t offset, const char *at) {
    if (from < 0 || to < from || to > B(source)->len) ray_panic("offset out of range", at);
    if (offset > INT64_MAX - (to - from)) ray_panic("offset out of range", at);
    char *out = writing(slot, offset, offset + (to - from), at);
    memmove(out, ray_data(B(source)) + from, (size_t)(to - from));
    return 0;
}
