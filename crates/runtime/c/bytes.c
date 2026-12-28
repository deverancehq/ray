/* The `bytes` library. Bytes share the layout of texts but hold anything.
 * Arguments are borrowed. */
#include <string.h>
#include "rose.h"

#define B(v) PTR(Text, v)

Val rose_bytes_of(Val text) { return rose_text(B(text)->data, B(text)->len); }

Val rose_bytes_fromList(Val values) {
    const List *list = PTR(List, values);
    Val out = rose_text("", 0);
    Buffer b = {0};
    for (int64_t i = 0; i < list->len; i++) {
        if (list->items[i] < 0 || list->items[i] > 255) {
            rose_free(b.data);
            rose_release(out, &rose_type_text);
            return 0;
        }
        char c = (char)list->items[i];
        rose_buffer_add(&b, &c, 1);
    }
    rose_release(out, &rose_type_text);
    return rose_box(rose_buffer_text(&b));
}

static int digit(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

Val rose_bytes_fromHex(Val text) {
    const Text *t = B(text);
    if (t->len % 2) return 0;
    Buffer b = {0};
    for (int64_t i = 0; i < t->len; i += 2) {
        int high = digit(t->data[i]), low = digit(t->data[i + 1]);
        if (high < 0 || low < 0) {
            rose_free(b.data);
            return 0;
        }
        char c = (char)(high * 16 + low);
        rose_buffer_add(&b, &c, 1);
    }
    return rose_box(rose_buffer_text(&b));
}

Val rose_bytes_toHex(Val data) {
    Buffer b = {0};
    rose_buffer_hex(&b, B(data)->data, (size_t)B(data)->len);
    return rose_buffer_text(&b);
}

/* Rejects truncated, overlong and surrogate sequences. */
static bool utf8(const unsigned char *s, int64_t n) {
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

Val rose_bytes_toText(Val data) {
    if (!utf8((const unsigned char *)B(data)->data, B(data)->len)) return 0;
    return rose_box(rose_text(B(data)->data, B(data)->len));
}

int64_t rose_bytes_length(Val data) { return B(data)->len; }

Val rose_bytes_at(Val data, int64_t position) {
    if (position < 0 || position >= B(data)->len) return 0;
    return rose_box((unsigned char)B(data)->data[position]);
}

Val rose_bytes_slice(Val data, int64_t from, int64_t to) {
    if (from < 0) from = 0;
    if (to > B(data)->len) to = B(data)->len;
    if (to <= from) return rose_text("", 0);
    return rose_text(B(data)->data + from, to - from);
}

Val rose_bytes_join(Val first, Val second) {
    Buffer b = {0};
    rose_buffer_add(&b, B(first)->data, (size_t)B(first)->len);
    rose_buffer_add(&b, B(second)->data, (size_t)B(second)->len);
    return rose_buffer_text(&b);
}
