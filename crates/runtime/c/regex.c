/* Regular expressions, through the system's libpcre2-8, loaded on first use. */
#include <dlfcn.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "rose.h"

#define UTF (0x00080000u | 0x00020000u | 0x04000000u) /* UTF, UCP, MATCH_INVALID_UTF */
#define EVERY (0x00000100u | 0x00000400u | 0x00001000u) /* global, unset is empty, measure */
#define NO_MATCH (-1)
#define TOO_SMALL (-48)

static struct {
    void *(*compile)(const char *, size_t, uint32_t, int *, size_t *, void *);
    void (*free_code)(void *);
    void *(*new_data)(const void *, void *);
    void (*free_data)(void *);
    int (*match)(const void *, const char *, size_t, size_t, uint32_t, void *, void *);
    size_t *(*offsets)(void *);
    int (*substitute)(const void *, const char *, size_t, size_t, uint32_t, void *, void *, const char *, size_t,
                      char *, size_t *);
    int (*message)(int, unsigned char *, size_t);
} pcre;

static bool loaded;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libpcre2-8.so.0", RTLD_NOW);
    if (!lib) return;
#define SYMBOL(field, name) if (!(*(void **)&pcre.field = dlsym(lib, "pcre2_" name "_8"))) return
    SYMBOL(compile, "compile"); SYMBOL(free_code, "code_free"); SYMBOL(new_data, "match_data_create_from_pattern");
    SYMBOL(free_data, "match_data_free"); SYMBOL(match, "match"); SYMBOL(offsets, "get_ovector_pointer");
    SYMBOL(substitute, "substitute"); SYMBOL(message, "get_error_message");
    loaded = true;
}

/* A pattern is part of the program: a wrong one stops it. */
static _Noreturn void refuse(const char *what, int code) {
    unsigned char detail[200] = "";
    char message[320];
    if (loaded) pcre.message(code, detail, sizeof detail);
    snprintf(message, sizeof message, "%s: %s", what, detail);
    rose_panic(message, "a pattern");
}

static void *compile(Val pattern) {
    pthread_once(&once, load);
    if (!loaded) rose_panic("patterns need libpcre2-8, which is not installed", "a pattern");
    int code = 0;
    size_t at = 0;
    Text *text = PTR(Text, pattern);
    void *compiled = pcre.compile(text->data, (size_t)text->len, UTF, &code, &at, 0);
    if (!compiled) refuse("not a pattern", code);
    return compiled;
}

/* The offsets of the whole match and each group, or how many is 0. */
static int search(void *compiled, void *data, Val value, size_t start) {
    Text *text = PTR(Text, value);
    int count = pcre.match(compiled, text->data, (size_t)text->len, start, 0, data, 0);
    if (count == NO_MATCH) return 0;
    if (count < 0) refuse("the pattern could not be matched", count);
    return count;
}

static Val part(Val value, const size_t *offsets, int i) {
    size_t from = offsets[2 * i], to = offsets[2 * i + 1];
    bool set = from != (size_t)-1 && to >= from;
    return rose_text(set ? PTR(Text, value)->data + from : "", set ? (int64_t)(to - from) : 0);
}

Val rose_text_matches(Val value, Val pattern) {
    void *compiled = compile(pattern), *data = pcre.new_data(compiled, 0);
    int count = search(compiled, data, value, 0);
    pcre.free_data(data);
    pcre.free_code(compiled);
    return count > 0;
}

Val rose_text_firstMatch(Val value, Val pattern) {
    void *compiled = compile(pattern), *data = pcre.new_data(compiled, 0);
    int count = search(compiled, data, value, 0);
    Val found = 0;
    if (count) {
        found = rose_list_new(count);
        for (int i = 0; i < count; i++) rose_list_push(found, part(value, pcre.offsets(data), i));
    }
    pcre.free_data(data);
    pcre.free_code(compiled);
    return found ? rose_box(found) : 0;
}

Val rose_text_allMatches(Val value, Val pattern) {
    void *compiled = compile(pattern), *data = pcre.new_data(compiled, 0);
    Text *text = PTR(Text, value);
    Val out = rose_list_new(4);
    for (size_t start = 0; start <= (size_t)text->len;) {
        if (!search(compiled, data, value, start)) break;
        const size_t *offsets = pcre.offsets(data);
        rose_list_push(out, part(value, offsets, 0));
        /* After an empty match, go on from the next character. */
        start = offsets[1] > offsets[0] ? offsets[1] : offsets[1] + 1;
        while (start < (size_t)text->len && (text->data[start] & 0xC0) == 0x80) start++;
    }
    pcre.free_data(data);
    pcre.free_code(compiled);
    return out;
}

Val rose_text_replaceMatches(Val value, Val pattern, Val replacement) {
    void *compiled = compile(pattern);
    Text *text = PTR(Text, value), *with = PTR(Text, replacement);
    size_t length = 0;
    int result = pcre.substitute(compiled, text->data, (size_t)text->len, 0, EVERY, 0, 0, with->data,
                                 (size_t)with->len, 0, &length);
    if (result < 0 && result != TOO_SMALL) refuse("the replacement could not be made", result);
    char *out = malloc(length + 1);
    if (!out) rose_panic("out of memory", "a pattern");
    result = pcre.substitute(compiled, text->data, (size_t)text->len, 0, EVERY, 0, 0, with->data, (size_t)with->len,
                             out, &length);
    if (result < 0) refuse("the replacement could not be made", result);
    Val made = rose_text(out, (int64_t)length);
    free(out);
    pcre.free_code(compiled);
    return made;
}
