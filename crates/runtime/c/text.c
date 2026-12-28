/* Text is immutable UTF-8; positions count characters. */
#include <ctype.h>
#include <errno.h>
#include <malloc.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include "rose.h"

Val rose_text(const char *data, int64_t len) {
    Text *t = rose_alloc(sizeof(Text) + (size_t)len + 1);
    t->rc = 1;
    t->len = len;
    t->characters = -1;
    t->cursor = 0;
    memcpy(t->data, data, (size_t)len);
    return VAL(t);
}

/* Reading a text character by character must not allocate: the one byte texts
 * are made once and are immortal. */
static struct { int64_t rc, len, characters, cursor; char data[8]; } letters[128];

__attribute__((constructor)) static void make_letters(void) {
    for (int i = 0; i < 128; i++) {
        letters[i].rc = -1;
        letters[i].len = letters[i].characters = 1;
        letters[i].data[0] = (char)i;
    }
}

static Val piece(const char *data, int64_t len) {
    return len == 1 && !(data[0] & 0x80) ? VAL(&letters[(unsigned char)data[0]]) : rose_text(data, len);
}

Val rose_cstring(const char *s) { return rose_text(s, (int64_t)strlen(s)); }

#define T(v) PTR(Text, v)

/* Takes over `parts[0]`: when nobody else holds it, the rest is appended in
 * place. Capacity grows geometrically, so a loop of appends is linear. */
Val rose_text_concat(const Val *parts, int64_t count) {
    int64_t total = 0;
    for (int64_t i = 0; i < count; i++) total += T(parts[i])->len;
    Text *first = T(parts[0]), *out;
    size_t needed = sizeof(Text) + (size_t)total + 1;
    int64_t at = first->len;
    /* A second reference to the same text would make the count at least two. */
    if (__atomic_load_n(&first->rc, __ATOMIC_ACQUIRE) == 1) {
        rose_text_forget(first);
        size_t held = malloc_usable_size(first);
        out = held >= needed ? first : rose_realloc(first, needed > held * 2 ? needed : held * 2);
    } else {
        out = rose_alloc(needed);
        out->rc = 1;
        out->cursor = 0;
        memcpy(out->data, first->data, (size_t)first->len);
        rose_release(parts[0], &rose_type_text);
    }
    for (int64_t i = 1; i < count; i++) {
        memcpy(out->data + at, T(parts[i])->data, (size_t)T(parts[i])->len);
        at += T(parts[i])->len;
    }
    out->data[total] = 0;
    out->len = total;
    /* What was there stays where it was: the cursor holds. */
    out->characters = -1;
    return VAL(out);
}

static bool starts_character(char c) { return ((unsigned char)c & 0xC0) != 0x80; }

int64_t rose_text_length(Val v) {
    Text *t = T(v);
    int64_t n = __atomic_load_n(&t->characters, __ATOMIC_RELAXED);
    if (n >= 0) return n;
    n = 0;
    for (int64_t i = 0; i < t->len; i++) n += starts_character(t->data[i]);
    __atomic_store_n(&t->characters, n, __ATOMIC_RELAXED);
    return n;
}

/* The byte where character `index` starts, `index` being within the text. It
 * walks from the nearest of the start, the end and the last place asked for, so
 * that reading a text in order costs the same however long it is. */
/* A long text is read anywhere at the same cost: every `STRIDE`th character has
 * its position written down, the first time it is needed. */
#define LONG_TEXT 4096
#define STRIDE 64

static const int64_t *index_of_positions(Text *t, int64_t total) {
    int64_t saved = __atomic_load_n(&t->cursor, __ATOMIC_ACQUIRE);
    if (saved < 0) return (const int64_t *)(intptr_t)-saved;
    int64_t *made = malloc((size_t)(total / STRIDE + 1) * sizeof *made);
    if (!made) rose_panic("out of memory", "");
    int64_t at = 0;
    for (int64_t i = 0; i < t->len; i++) {
        if (!starts_character(t->data[i])) continue;
        if (at % STRIDE == 0) made[at / STRIDE] = i;
        at++;
    }
    /* Another thread may have been first. */
    if (!__atomic_compare_exchange_n(&t->cursor, &saved, -(int64_t)(intptr_t)made, false, __ATOMIC_ACQ_REL,
                                     __ATOMIC_ACQUIRE)) {
        free(made);
        return index_of_positions(t, total);
    }
    return made;
}

void rose_text_forget(Text *t) {
    if (t->cursor < 0) free((void *)(intptr_t)-t->cursor);
    t->cursor = 0;
}

static int64_t byte_of(Val v, int64_t index) {
    Text *t = T(v);
    int64_t total = rose_text_length(v);
    if (total == t->len) return index; /* ASCII */
    if (index >= total) return t->len;
    if (t->len >= LONG_TEXT) {
        const int64_t *positions = index_of_positions(t, total);
        int64_t block = index / STRIDE, left = index % STRIDE, byte = positions[block];
        /* A stretch that is all ASCII needs no walking. */
        if ((block + 1) * STRIDE <= total && ((block + 1) * STRIDE < total ? positions[block + 1] : t->len) - byte == STRIDE)
            return byte + left;
        for (; left; left--)
            do byte++; while (byte < t->len && !starts_character(t->data[byte]));
        return byte;
    }
    int64_t saved = __atomic_load_n(&t->cursor, __ATOMIC_RELAXED);
    int64_t at = saved >> 32, byte = saved & 0xFFFFFFFF;
    int64_t distance = index > at ? index - at : at - index;
    if (index < distance) at = byte = 0;
    else if (total - index < distance) at = total, byte = t->len;
    while (at < index) {
        do byte++; while (byte < t->len && !starts_character(t->data[byte]));
        at++;
    }
    while (at > index) {
        do byte--; while (byte > 0 && !starts_character(t->data[byte]));
        at--;
    }
    __atomic_store_n(&t->cursor, at << 32 | byte, __ATOMIC_RELAXED);
    return byte;
}

int64_t rose_text_compare(Val a, Val b) {
    unsigned char first = (unsigned char)T(a)->data[0], other = (unsigned char)T(b)->data[0];
    /* Decided by the first byte in most cases; empty texts end in zero. */
    if (first != other && T(a)->len && T(b)->len) return first < other ? -1 : 1;
    int64_t n = T(a)->len < T(b)->len ? T(a)->len : T(b)->len;
    int c = memcmp(T(a)->data, T(b)->data, (size_t)n);
    if (c) return c < 0 ? -1 : 1;
    return T(a)->len < T(b)->len ? -1 : T(a)->len > T(b)->len;
}

static const char *find(const char *from, const char *end, Val part) {
    if (T(part)->len == 0) return from;
    return memmem(from, (size_t)(end - from), T(part)->data, (size_t)T(part)->len);
}

int64_t rose_text_contains(Val v, Val part) { return find(T(v)->data, T(v)->data + T(v)->len, part) != 0; }

int64_t rose_text_starts_with(Val v, Val p) {
    return T(v)->len >= T(p)->len && !memcmp(T(v)->data, T(p)->data, (size_t)T(p)->len);
}

int64_t rose_text_ends_with(Val v, Val p) {
    return T(v)->len >= T(p)->len && !memcmp(T(v)->data + T(v)->len - T(p)->len, T(p)->data, (size_t)T(p)->len);
}

/* An empty separator splits into characters. */
Val rose_text_split(Val v, Val separator) {
    Val out = rose_list_new(0);
    const char *from = T(v)->data, *end = from + T(v)->len;
    if (T(separator)->len == 0) {
        while (from < end) {
            const char *next = from + 1;
            while (next < end && !starts_character(*next)) next++;
            rose_list_push(out, rose_text(from, next - from));
            from = next;
        }
        return out;
    }
    const char *hit;
    while ((hit = find(from, end, separator))) {
        rose_list_push(out, rose_text(from, hit - from));
        from = hit + T(separator)->len;
    }
    rose_list_push(out, rose_text(from, end - from));
    return out;
}

Val rose_text_replace(Val v, Val old, Val new) {
    Buffer b = {0};
    const char *from = T(v)->data, *end = from + T(v)->len, *hit;
    while (T(old)->len && (hit = find(from, end, old))) {
        rose_buffer_add(&b, from, (size_t)(hit - from));
        rose_buffer_add(&b, T(new)->data, (size_t)T(new)->len);
        from = hit + T(old)->len;
    }
    rose_buffer_add(&b, from, (size_t)(end - from));
    return rose_buffer_text(&b);
}

Val rose_text_trim(Val v) {
    const char *from = T(v)->data, *end = from + T(v)->len;
    while (from < end && isspace((unsigned char)*from)) from++;
    while (end > from && isspace((unsigned char)end[-1])) end--;
    return rose_text(from, end - from);
}

/* shortcut: ASCII case mapping only; use ICU if other alphabets matter. */
static Val mapped(Val v, int (*map)(int)) {
    Val out = rose_text(T(v)->data, T(v)->len);
    for (int64_t i = 0; i < T(out)->len; i++)
        if ((unsigned char)T(out)->data[i] < 128) T(out)->data[i] = (char)map((unsigned char)T(out)->data[i]);
    return out;
}

Val rose_text_upper(Val v) { return mapped(v, toupper); }
Val rose_text_lower(Val v) { return mapped(v, tolower); }

/* Characters [from, to), clamped to the text. */
Val rose_text_slice(Val v, int64_t from, int64_t to) {
    int64_t total = rose_text_length(v);
    if (from < 0) from = 0;
    if (to > total) to = total;
    if (to <= from) return rose_text("", 0);
    int64_t start = byte_of(v, from);
    int64_t end;
    if (to - from <= 4 && total != T(v)->len) {
        /* A few characters: walk on from the start rather than search again. */
        const char *data = T(v)->data;
        end = start;
        for (int64_t i = from; i < to; i++)
            do end++; while (end < T(v)->len && !starts_character(data[end]));
    } else {
        end = byte_of(v, to);
    }
    return piece(T(v)->data + start, end - start);
}

Val rose_text_to_integer(Val v) {
    const char *s = T(v)->data;
    char *end;
    if (!(isdigit((unsigned char)*s) || *s == '-')) return 0;
    errno = 0;
    long long n = strtoll(s, &end, 10);
    if (errno || end != s + T(v)->len || end == s) return 0;
    return rose_box(n);
}

/* At most six decimals: anything longer would lose precision. */
int rose_parse_decimal(const char *s, const char *stop, Val *out) {
    bool negative = s < stop && *s == '-';
    if (negative) s++;
    if (s >= stop || !isdigit((unsigned char)*s)) return 0;
    int64_t n = 0;
    int decimals = -1;
    for (; s < stop; s++) {
        if (*s == '.' && decimals < 0) { decimals = 0; continue; }
        if (!isdigit((unsigned char)*s)) return 0;
        if (decimals >= 6) return 0;
        if (__builtin_mul_overflow(n, 10, &n) || __builtin_add_overflow(n, *s - '0', &n)) return 0;
        if (decimals >= 0) decimals++;
    }
    if (decimals == 0) return 0;
    for (int i = decimals < 0 ? 0 : decimals; i < 6; i++)
        if (__builtin_mul_overflow(n, 10, &n)) return 0;
    *out = negative ? -n : n;
    return 1;
}

Val rose_text_to_decimal(Val v) {
    Val out;
    return rose_parse_decimal(T(v)->data, T(v)->data + T(v)->len, &out) ? rose_box(out) : 0;
}

Val rose_text_to_float(Val v) {
    const char *s = T(v)->data;
    char *end;
    if (!(isdigit((unsigned char)*s) || *s == '-')) return 0;
    double d = strtod(s, &end);
    if (end != s + T(v)->len || end == s || !__builtin_isfinite(d)) return 0;
    Val bits;
    memcpy(&bits, &d, 8);
    return rose_box(bits);
}

Val rose_text_repeat(Val v, int64_t times) {
    if (times <= 0 || !T(v)->len) return rose_text("", 0);
    if (times > (1 << 28) / T(v)->len) rose_panic("`repeat` is too large", "");
    Buffer b = {0};
    for (int64_t i = 0; i < times; i++) rose_buffer_add(&b, T(v)->data, (size_t)T(v)->len);
    return rose_buffer_text(&b);
}

/* Position in characters of the first occurrence. */
Val rose_text_index_of(Val v, Val part) {
    const char *hit = find(T(v)->data, T(v)->data + T(v)->len, part);
    if (!hit) return 0;
    int64_t n = 0;
    for (const char *s = T(v)->data; s < hit; s++) n += starts_character(*s);
    return rose_box(n);
}
