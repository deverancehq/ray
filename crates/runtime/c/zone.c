/* Time zones, read from the system's TZif files without touching the process
 * environment, so that threads can ask at once. */
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rose.h"

#define FILE_LIMIT (1 << 20)

static int64_t big(const unsigned char *p, int n) {
    uint64_t v = 0;
    for (int i = 0; i < n; i++) v = v << 8 | p[i];
    if (n == 4) return (int32_t)v;
    return (int64_t)v;
}

static bool plain_name(const char *name, size_t n) {
    if (!n || n > 64 || name[0] == '/' || strstr(name, "..")) return false;
    for (size_t i = 0; i < n; i++)
        if (!isalnum((unsigned char)name[i]) && !strchr("/_+-", name[i])) return false;
    return true;
}

/* Days from 1970-01-01 to the first day of a month. */
static int64_t days(int64_t year, int month) {
    year -= month <= 2;
    int64_t era = (year >= 0 ? year : year - 399) / 400, of_era = year - era * 400;
    int64_t of_year = (153 * ((month + 9) % 12) + 2) / 5;
    return era * 146097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719468;
}

/* `name` or `<+03>`, then an offset `[+-]h[:mm[:ss]]`. */
static const char *skip_name(const char *s) {
    if (*s == '<') {
        const char *end = strchr(s, '>');
        return end ? end + 1 : s + strlen(s);
    }
    while (isalpha((unsigned char)*s)) s++;
    return s;
}

static const char *clock_value(const char *s, int64_t *seconds) {
    int sign = *s == '-' ? -1 : 1;
    if (*s == '-' || *s == '+') s++;
    int64_t total = 0, unit = 3600;
    while (unit) {
        char *end;
        total += strtol(s, &end, 10) * unit;
        s = end;
        unit /= 60;
        if (*s != ':') break;
        s++;
    }
    *seconds = sign * total;
    return s;
}

/* `Mm.w.d[/time]`: the moment of `year`, in local time, that the rule names. */
static const char *rule(const char *s, int64_t year, int64_t *moment) {
    *moment = 0;
    if (*s != 'M') return s + strlen(s);
    char *end;
    int month = (int)strtol(s + 1, &end, 10);
    int week = (int)strtol(*end ? end + 1 : end, &end, 10);
    int weekday = (int)strtol(*end ? end + 1 : end, &end, 10);
    int64_t at = 7200;
    const char *rest = end;
    if (*rest == '/') rest = clock_value(rest + 1, &at);
    int64_t first = days(year, month), next = days(month == 12 ? year + 1 : year, month % 12 + 1);
    int64_t day = first + (weekday - (first + 4) % 7 + 7) % 7 + (week - 1) * 7;
    while (day >= next) day -= 7;
    *moment = day * 86400 + at;
    return rest;
}

/* The POSIX rule at the end of a file, for moments after its last change. */
static bool from_rule(const char *s, int64_t when, int64_t *offset) {
    int64_t standard, daylight;
    s = skip_name(s);
    if (!*s) return false;
    s = clock_value(s, &standard);
    standard = -standard;
    *offset = standard;
    if (!*s) return true;
    s = skip_name(s);
    daylight = standard + 3600;
    if (*s && *s != ',') {
        s = clock_value(s, &daylight);
        daylight = -daylight;
    }
    if (*s != ',') return true;
    int64_t local = when + standard, day = local >= 0 ? local / 86400 : (local - 86399) / 86400;
    int64_t year = 1970 + day / 366;
    while (days(year + 1, 1) <= day) year++;
    while (days(year, 1) > day) year--;
    int64_t start, end;
    s = rule(s + 1, year, &start);
    if (*s != ',') return true;
    rule(s + 1, year, &end);
    start -= standard;
    end -= daylight;
    bool summer = start < end ? when >= start && when < end : when >= start || when < end;
    if (summer) *offset = daylight;
    return true;
}

/* Seconds to add to UTC in `data` at `when`; false if it is not a TZif file. */
static bool lookup(const unsigned char *data, size_t n, int64_t when, int64_t *offset) {
    size_t at = 0;
    for (int block = 0; block < 2; block++) {
        if (at + 44 > n || memcmp(data + at, "TZif", 4) || data[at + 4] < '2') return false;
        const unsigned char *h = data + at + 20;
        int64_t ut = big(h, 4), std = big(h + 4, 4), leap = big(h + 8, 4), times = big(h + 12, 4),
                types = big(h + 16, 4), chars = big(h + 20, 4);
        if (ut < 0 || std < 0 || leap < 0 || times < 0 || types < 1 || chars < 0 || ut > 4096 || std > 4096 ||
            leap > 4096 || times > 65536 || types > 256 || chars > 4096)
            return false;
        int width = block ? 8 : 4;
        size_t size = (size_t)(times * width + times + types * 6 + chars + leap * (width + 4) + std + ut);
        at += 44;
        if (at + size > n) return false;
        if (!block) { at += size; continue; }
        const unsigned char *moments = data + at, *indices = moments + times * 8, *kinds = indices + times;
        int64_t found = -1;
        for (int64_t i = 0; i < times && big(moments + i * 8, 8) <= when; i++) found = i;
        int64_t kind = 0;
        if (found >= 0) kind = indices[found];
        if (kind >= types) return false;
        *offset = big(kinds + kind * 6, 4);
        if (found == times - 1) {
            /* Past the last change: the footer says how it goes on. */
            const char *footer = (const char *)data + at + size;
            if (at + size + 2 <= n && *footer == '\n') {
                int64_t ruled;
                if (from_rule(footer + 1, when, &ruled)) *offset = ruled;
            }
        }
        return true;
    }
    return false;
}

static Val failure(const char *message, Val *error) {
    Val out = rose_record(1);
    PTR(Record, out)->fields[0] = rose_cstring(message);
    *error = out;
    return 0;
}

Val rose_time_offset(Val instant, Val zone, Val *error) {
    const Text *name = PTR(Text, zone);
    if ((size_t)name->len != strlen(name->data) || !plain_name(name->data, (size_t)name->len))
        return failure("invalid time zone name", error);
    char path[128];
    snprintf(path, sizeof path, "/usr/share/zoneinfo/%s", name->data);
    FILE *f = fopen(path, "rb");
    if (!f) return failure("unknown time zone", error);
    unsigned char *data = rose_alloc(FILE_LIMIT + 1);
    size_t n = fread(data, 1, FILE_LIMIT, f);
    fclose(f);
    data[n] = 0;
    int64_t offset = 0, when = instant >= 0 ? instant / 1000 : (instant - 999) / 1000;
    bool ok = lookup(data, n, when, &offset);
    rose_free(data);
    if (!ok) return failure("unknown time zone", error);
    return offset * 1000;
}
