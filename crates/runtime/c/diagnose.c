/* Why a test failed, written as the compiler writes its errors: the line of
 * the source, a mark under what was checked and what the values were. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ray.h"

static Buffer report; /* the diagnostics of the test being run */
static Buffer notes;  /* `= ...` lines for the next one */

/* The colours of the compiler's messages; `rayline test` asks for them when a
 * person reads the report in a terminal. */
const char *ray_paint(const char *code) {
    static int wanted = -1;
    if (wanted < 0) wanted = getenv("RAY_TEST_COLOR") != 0;
    return wanted ? code : "";
}

#define RED ray_paint("\x1b[1;31m")
#define BLUE ray_paint("\x1b[1;34m")
#define BOLD ray_paint("\x1b[1m")
#define PLAIN ray_paint("\x1b[0m")

void ray_diagnose_reset(void) {
    ray_free(report.data);
    ray_free(notes.data);
    report = (Buffer){0};
    notes = (Buffer){0};
}

const char *ray_diagnose_text(size_t *length) {
    *length = report.len;
    return report.data ? report.data : "";
}

/* Takes the report away, to put it back after trying smaller cases. */
Buffer ray_diagnose_take(void) {
    Buffer taken = report;
    report = (Buffer){0};
    return taken;
}

void ray_diagnose_put(Buffer kept) {
    ray_free(report.data);
    report = kept;
}

/* The line `number` of the file, without its ending; false if it is gone. */
static bool source_line(const char *path, int64_t number, char *out, size_t room) {
    FILE *file = fopen(path, "r");
    if (!file) return false;
    int64_t line = 1;
    size_t n = 0;
    int c;
    while ((c = fgetc(file)) != EOF && line <= number) {
        if (c == '\n') line++;
        else if (line == number && n + 1 < room) out[n++] = (char)c;
    }
    fclose(file);
    out[n] = 0;
    return line >= number;
}

/* The bytes that `characters` characters take from `at`. */
static size_t bytes_of(const char *at, int64_t characters) {
    size_t n = 0;
    while (at[n] && characters > 0) {
        n++;
        while (((unsigned char)at[n] & 0xC0) == 0x80) n++;
        characters--;
    }
    return n;
}

/* `= `total` is 7`: the value of the part of the line at `column`. */
void ray_test_note(const char *path, int64_t line, int64_t column, int64_t length, const char *fallback, Val value,
                   const RayType *t) {
    char source[512];
    ray_buffer_str(&notes, "= ");
    if (length > 0 && source_line(path, line, source, sizeof source)) {
        const char *from = source + bytes_of(source, column - 1);
        ray_buffer_str(&notes, "`");
        ray_buffer_add(&notes, from, bytes_of(from, length));
        ray_buffer_str(&notes, "`");
    } else {
        ray_buffer_str(&notes, fallback);
    }
    ray_buffer_str(&notes, " is ");
    if (t->kind == K_TEXT) {
        ray_buffer_quoted(&notes, PTR(Text, value)->data, (size_t)PTR(Text, value)->len);
    } else {
        Val shown = ray_show(value, t);
        ray_buffer_add(&notes, PTR(Text, shown)->data, (size_t)PTR(Text, shown)->len);
        ray_release(shown, &ray_type_text);
    }
    ray_buffer_str(&notes, "\n");
}

void ray_test_remark(const char *text) {
    ray_buffer_str(&notes, "= ");
    ray_buffer_str(&notes, text);
    ray_buffer_str(&notes, "\n");
}

/* One diagnostic with the notes gathered so far. `column` 0 marks the whole line. */
void ray_diagnose(const char *message, const char *path, int64_t line, int64_t column, int64_t length) {
    char source[512], head[1024], gutter[32];
    int width = snprintf(gutter, sizeof gutter, "%lld", (long long)line);
    if (report.len) ray_buffer_str(&report, "\n");
    snprintf(head, sizeof head, "%serror%s%s: %s%s\n%*s%s-->%s %s:%lld", RED, PLAIN, BOLD, message, PLAIN, width, "",
             BLUE, PLAIN, path, (long long)line);
    ray_buffer_str(&report, head);
    if (column > 0) {
        snprintf(head, sizeof head, ":%lld", (long long)column);
        ray_buffer_str(&report, head);
    }
    ray_buffer_str(&report, "\n");
    if (line > 0 && source_line(path, line, source, sizeof source)) {
        size_t indent = strspn(source, " \t");
        if (column <= 0) {
            column = (int64_t)indent + 1;
            length = (int64_t)strlen(source + indent);
        }
        snprintf(head, sizeof head, "%*s %s|%s\n%s%s |%s %s\n%*s %s|%s %*s%s", width, "", BLUE, PLAIN, BLUE, gutter,
                 PLAIN, source, width, "", BLUE, PLAIN, (int)(column - 1), "", RED);
        ray_buffer_str(&report, head);
        for (int64_t i = 0; i < length && i < 200; i++) ray_buffer_str(&report, "^");
        ray_buffer_str(&report, PLAIN);
        ray_buffer_str(&report, "\n");
    }
    for (size_t at = 0; at < notes.len;) {
        const char *end = memchr(notes.data + at, '\n', notes.len - at);
        size_t n = end ? (size_t)(end - notes.data - at) + 1 : notes.len - at;
        snprintf(head, sizeof head, "%*s %s=%s", width, "", BLUE, PLAIN);
        ray_buffer_str(&report, head);
        ray_buffer_add(&report, notes.data + at + 1, n - 1); /* after its `=` */
        at += n;
    }
    notes.len = 0;
    ray_test_mark_failed();
}

/* What holds for the whole failure, such as the generated case. */
void ray_diagnose_footer(const char *line) {
    ray_buffer_str(&report, "  ");
    ray_buffer_str(&report, BLUE);
    ray_buffer_str(&report, "=");
    ray_buffer_str(&report, PLAIN);
    ray_buffer_str(&report, " ");
    ray_buffer_str(&report, line);
    ray_buffer_str(&report, "\n");
}

/* A panic says where as `file:line`. */
void ray_diagnose_panic(const char *message, const char *at) {
    char path[512];
    int64_t line = 0;
    const char *colon = strrchr(at, ':');
    snprintf(path, sizeof path, "%.*s", colon ? (int)(colon - at) : 0, at);
    if (colon) line = strtoll(colon + 1, 0, 10);
    char title[1100];
    snprintf(title, sizeof title, "the test stopped: %s", message);
    ray_diagnose(title, path, line, 0, 0);
}
