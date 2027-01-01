/* `Decimal`: an exact number with 18 places in 128 bits, about ±1.7e20.
 *
 * A number of up to 6 places within about ±4.6e12 is held in the value itself:
 * the low bit, never set in a pointer, says so, and the rest counts millionths.
 * Any other one is an immutable, counted object, as a text is. */
#include <stdio.h>
#include <string.h>
#include "ray.h"

#define PLACES 18
static const __int128 SCALE = 1000000000000000000;
/* A millionth, and the first value too large to be held inline. */
static const __int128 STEP = 1000000000000;
static const __int128 LIMIT = (__int128)1000000000000 << 62;

__int128 ray_decimal_value(Val v) {
    if (v & 1) return (__int128)((int64_t)v >> 1) * STEP;
    const Decimal *d = PTR(Decimal, v);
    return (__int128)(((unsigned __int128)(uint64_t)d->high << 64) | d->low);
}

Val ray_decimal(__int128 value) {
    if (value >= -LIMIT && value < LIMIT) {
        __int128 millionths = value / STEP;
        if (millionths * STEP == value) return (Val)(((uint64_t)(int64_t)millionths << 1) | 1);
    }
    Decimal *d = ray_alloc(sizeof *d);
    d->rc = 1;
    d->low = (uint64_t)value;
    d->high = (int64_t)(value >> 64);
    return VAL(d);
}

/* Products and quotients of two decimals need twice the width on the way. */
static Val narrowed(_BitInt(256) wide, const char *at) {
    __int128 out = (__int128)wide;
    if (out != wide) ray_panic("overflow", at);
    return ray_decimal(out);
}

Val ray_decimal_add(Val a, Val b, const char *at) {
    /* Two inline values add as they are, without widening. */
    int64_t sum;
    if ((a & b & 1) && !__builtin_mul_overflow(((int64_t)a >> 1) + ((int64_t)b >> 1), 2, &sum)) return (Val)(sum | 1);
    __int128 out;
    if (__builtin_add_overflow(ray_decimal_value(a), ray_decimal_value(b), &out)) ray_panic("overflow", at);
    return ray_decimal(out);
}

Val ray_decimal_subtract(Val a, Val b, const char *at) {
    int64_t rest;
    if ((a & b & 1) && !__builtin_mul_overflow(((int64_t)a >> 1) - ((int64_t)b >> 1), 2, &rest)) return (Val)(rest | 1);
    __int128 out;
    if (__builtin_sub_overflow(ray_decimal_value(a), ray_decimal_value(b), &out)) ray_panic("overflow", at);
    return ray_decimal(out);
}

Val ray_decimal_multiply(Val a, Val b, const char *at) {
    __int128 x = ray_decimal_value(a), y = ray_decimal_value(b), by = SCALE, out;
    /* A price times 3 or 0.16 has zeros to spare: taking them from one factor
     * keeps the product in 128 bits, where dividing is far cheaper. */
    while (by > 1 && y % 1000 == 0) y /= 1000, by /= 1000;
    while (by > 1 && y % 10 == 0) y /= 10, by /= 10;
    if (!__builtin_mul_overflow(x, y, &out)) return ray_decimal(by == 1 ? out : out / by);
    return narrowed((_BitInt(256))x * y / by, at);
}

Val ray_decimal_divide(Val a, Val b, const char *at) {
    __int128 by = ray_decimal_value(b);
    if (!by) ray_panic("division by zero", at);
    return narrowed((_BitInt(256))ray_decimal_value(a) * SCALE / by, at);
}

Val ray_decimal_negate(Val a, const char *at) {
    __int128 out;
    if (__builtin_sub_overflow((__int128)0, ray_decimal_value(a), &out)) ray_panic("overflow", at);
    return ray_decimal(out);
}

int64_t ray_decimal_compare(Val a, Val b) {
    if (a & b & 1) return ((int64_t)a > (int64_t)b) - ((int64_t)a < (int64_t)b);
    __int128 x = ray_decimal_value(a), y = ray_decimal_value(b);
    return (x > y) - (x < y);
}

Val ray_decimal_from_integer(int64_t v) { return ray_decimal((__int128)v * SCALE); }

int64_t ray_decimal_to_integer(Val v, const char *at) {
    __int128 whole = ray_decimal_value(v) / SCALE;
    if (whole != (int64_t)whole) ray_panic("the number does not fit in Integer", at);
    return (int64_t)whole;
}

Val ray_decimal_to_float(Val v) {
    double out = (double)ray_decimal_value(v) / (double)SCALE;
    Val bits;
    memcpy(&bits, &out, 8);
    return bits;
}

/* `-12.5`; zeros beyond the last place are accepted, other digits are not. */
bool ray_decimal_read(const char *s, size_t length, __int128 *out) {
    size_t i = 0;
    bool negative = length && s[0] == '-';
    if (negative) i++;
    __int128 value = 0;
    int digits = 0, after = -1;
    for (; i < length; i++) {
        if (s[i] == '.' && after < 0 && digits) {
            after = 0;
            continue;
        }
        if (s[i] < '0' || s[i] > '9') return false;
        if (after >= PLACES) {
            if (s[i] != '0') return false;
            continue;
        }
        if (__builtin_mul_overflow(value, 10, &value) || __builtin_add_overflow(value, s[i] - '0', &value)) return false;
        digits++;
        if (after >= 0) after++;
    }
    if (!digits || !after) return false;
    for (int scale = after < 0 ? 0 : after; scale < PLACES; scale++)
        if (__builtin_mul_overflow(value, 10, &value)) return false;
    *out = negative ? -value : value;
    return true;
}

/* Without trailing zeros: `3`, `0.3`. `out` holds RAY_SCALAR bytes. */
size_t ray_decimal_format(char *out, Val v) {
    __int128 value = ray_decimal_value(v);
    unsigned __int128 magnitude = value < 0 ? -(unsigned __int128)value : (unsigned __int128)value;
    unsigned __int128 whole = magnitude / (unsigned __int128)SCALE;
    uint64_t fraction = (uint64_t)(magnitude % (unsigned __int128)SCALE);
    char digits[48];
    size_t n = 0;
    do digits[n++] = (char)('0' + (int)(whole % 10));
    while (whole /= 10);
    size_t length = 0;
    if (value < 0) out[length++] = '-';
    while (n) out[length++] = digits[--n];
    if (fraction) {
        length += (size_t)snprintf(out + length, RAY_SCALAR - length, ".%018llu", (unsigned long long)fraction);
        while (out[length - 1] == '0') length--;
    }
    out[length] = 0;
    return length;
}
