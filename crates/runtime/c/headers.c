#include <ctype.h>
#include <string.h>
#include "http.h"

const RoseType rose_type_headers = { K_MAP, "Map", &rose_type_text, &rose_type_text, 0, 0 };

static bool token(char c) { return isalnum((unsigned char)c) || (c && strchr("!#$%&'*+-.^_`|~", c)); }

bool rose_header_valid(const Text *name, const Text *value) {
    if (!name->len) return false;
    for (int64_t i = 0; i < name->len; i++)
        if (!token(name->data[i])) return false;
    for (int64_t i = 0; i < value->len; i++) {
        char c = value->data[i];
        if (c == '\r' || c == '\n' || !c) return false;
    }
    return true;
}

/* False for a line that is not a header. */
bool rose_header_add(Val headers, const char *line, size_t n) {
    while (n && (line[n - 1] == '\r' || line[n - 1] == '\n' || line[n - 1] == ' ' || line[n - 1] == '\t')) n--;
    const char *colon = memchr(line, ':', n);
    if (!colon || colon == line) return false;
    size_t name_length = (size_t)(colon - line);
    for (size_t i = 0; i < name_length; i++)
        if (!token(line[i])) return false;
    const char *value = colon + 1, *end = line + n;
    while (value < end && (*value == ' ' || *value == '\t')) value++;
    Val name = rose_text(line, (int64_t)name_length);
    for (size_t i = 0; i < name_length; i++) PTR(Text, name)->data[i] = (char)tolower((unsigned char)line[i]);
    Val text;
    int64_t found = rose_map_find(headers, name);
    if (found >= 0) {
        /* Repeated headers are one list. */
        const Text *previous = PTR(Text, PTR(Map, headers)->values[found]);
        Buffer joined = {0};
        rose_buffer_add(&joined, previous->data, (size_t)previous->len);
        rose_buffer_str(&joined, ", ");
        rose_buffer_add(&joined, value, (size_t)(end - value));
        text = rose_buffer_text(&joined);
    } else {
        text = rose_text(value, end - value);
    }
    rose_map_set(headers, name, text, &rose_type_headers);
    return true;
}
