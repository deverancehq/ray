/* Panics, unhandled errors and test results. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ray.h"

_Thread_local jmp_buf *ray_recovery;

struct RayFrame {
    RayFrame *prev;
    int64_t count;
    Val **slots;
    const RayType **types;
};
_Thread_local RayFrame *ray_frames;

void ray_frame_enter(RayFrame *frame, int64_t count, Val **slots, const RayType **types) {
    frame->prev = ray_frames;
    frame->count = count;
    frame->slots = slots;
    frame->types = types;
    ray_frames = frame;
}

void ray_frame_leave(void) {
    if (ray_frames) ray_frames = ray_frames->prev;
}

/* Releases every owned slot still live above a panic recovery point. */
static void unwind_frames(void) {
    while (ray_frames) {
        RayFrame *frame = ray_frames;
        ray_frames = frame->prev;
        for (int64_t i = 0; i < frame->count; i++) {
            Val *slot = frame->slots[i];
            if (slot && *slot) {
                Val value = *slot;
                *slot = 0;
                ray_release(value, frame->types[i]);
            }
        }
    }
}

_Noreturn void ray_panic(const char *message, const char *at) {
    fflush(stdout);
    fprintf(stderr, "panic: %s%s%s\n", message, *at ? " at " : "", at);
    unwind_frames();
    if (ray_recovery) longjmp(*ray_recovery, 1);
    _Exit(101);
}

_Noreturn void ray_permission_denied(const char *permission, const char *what, const char *value, const char *at) {
    fflush(stdout);
    fprintf(stderr, "error[permission]: no permission to %s `%.400s`\n", what, value);
    fprintf(stderr, " --> %s\n", *at ? at : "run time");
    fprintf(stderr, "  = note: the caller only granted `%s` with a fixed target\n", permission);
    fprintf(stderr, "  = help: widen the `uses %s(...)` permission in the calling signature\n", permission);
    _Exit(102);
}

static void print_value(FILE *out, Val v, const RayType *t) {
    Val text = ray_show(v, t);
    fwrite(PTR(Text, text)->data, 1, (size_t)PTR(Text, text)->len, out);
    ray_release(text, &ray_type_text);
}

void ray_unhandled(Val error, const RayType *t) {
    fflush(stdout);
    fputs("error: ", stderr);
    print_value(stderr, error, t);
    fputc('\n', stderr);
    ray_release(error, t);
    exit(1);
}

static int passed, failed;
static bool current_failed;
static const char *current;
static char *failure_text;
static size_t failure_len, failure_cap;

static const char *test_report_file(void) { return getenv("RAY_TEST_REPORT"); }
static const char *test_results_file(void) { return getenv("RAY_TEST_RESULTS"); }
static bool test_json(void) { return test_report_file() != 0; }

/* Selected tests: u32 count little-endian, then u32 length + UTF-8 bytes each. */
static int filter_state;
static uint32_t filter_count;
static char **filter_names;

static uint32_t read_le32(FILE *in, bool *ok) {
    unsigned char bytes[4];
    if (fread(bytes, 1, 4, in) != 4) {
        *ok = false;
        return 0;
    }
    return (uint32_t)bytes[0] | ((uint32_t)bytes[1] << 8) | ((uint32_t)bytes[2] << 16) | ((uint32_t)bytes[3] << 24);
}

static void load_filter(void) {
    if (filter_state) return;
    filter_state = -1;
    const char *path = getenv("RAY_TEST_FILTER_FILE");
    if (!path || !*path) return;
    FILE *in = fopen(path, "rb");
    if (!in) return;
    bool ok = true;
    uint32_t count = read_le32(in, &ok);
    if (!ok || count > 1000000u) {
        fclose(in);
        return;
    }
    char **names = count ? calloc(count, sizeof(char *)) : 0;
    if (count && !names) {
        fclose(in);
        return;
    }
    for (uint32_t i = 0; i < count; i++) {
        uint32_t len = read_le32(in, &ok);
        if (!ok || len > (64u << 20)) {
            ok = false;
            break;
        }
        char *name = malloc((size_t)len + 1);
        if (!name) {
            ok = false;
            break;
        }
        if (fread(name, 1, (size_t)len, in) != (size_t)len) {
            free(name);
            ok = false;
            break;
        }
        name[len] = 0;
        names[i] = name;
    }
    fclose(in);
    if (!ok) {
        if (names) {
            for (uint32_t i = 0; i < count; i++) free(names[i]);
            free(names);
        }
        return;
    }
    filter_names = names;
    filter_count = count;
    filter_state = 1;
}

static bool test_allowed(const char *name) {
    load_filter();
    if (filter_state != 1) return true;
    for (uint32_t i = 0; i < filter_count; i++) {
        if (strcmp(filter_names[i], name) == 0) return true;
    }
    return false;
}

static void add_failure(const char *at, const char *text, size_t length) {
    size_t need = strlen(at) + 2 + length + 2;
    if (failure_len + need + 1 > failure_cap) {
        size_t cap = failure_cap ? failure_cap * 2 : 256;
        while (cap < failure_len + need + 1) cap *= 2;
        char *next = realloc(failure_text, cap);
        if (!next) return;
        failure_text = next;
        failure_cap = cap;
    }
    if (failure_len) failure_text[failure_len++] = '\n';
    memcpy(failure_text + failure_len, at, strlen(at));
    failure_len += strlen(at);
    failure_text[failure_len++] = ':';
    failure_text[failure_len++] = ' ';
    memcpy(failure_text + failure_len, text, length);
    failure_len += length;
    failure_text[failure_len] = 0;
}

bool ray_test_failed(void) { return current_failed; }

void ray_test_begin(const char *name) {
    ray_sample_begin();
    current = name;
    current_failed = false;
    failure_len = 0;
    if (failure_text) failure_text[0] = 0;
}

static void fail_header(const char *at) {
    fflush(stdout);
    if (!current_failed) printf("FAIL   %s\n", current);
    current_failed = true;
    printf("       %s: ", at);
}

void ray_test_fail(const char *message, const char *at) {
    if (test_json()) {
        current_failed = true;
        add_failure(at, message, strlen(message));
        return;
    }
    fail_header(at);
    printf("%s\n", message);
}

void ray_test_error(Val error, const RayType *t, const char *at) {
    if (test_json()) {
        current_failed = true;
        Val text = ray_show(error, t);
        Buffer message = {0};
        ray_buffer_str(&message, "unhandled error: ");
        ray_buffer_add(&message, PTR(Text, text)->data, (size_t)PTR(Text, text)->len);
        add_failure(at, message.data ? message.data : "unhandled error", message.len);
        ray_free(message.data);
        ray_release(text, &ray_type_text);
        ray_release(error, t);
        return;
    }
    fail_header(at);
    fputs("unhandled error: ", stdout);
    print_value(stdout, error, t);
    fputc('\n', stdout);
    ray_release(error, t);
}

void ray_test_end(void);

static void write_json_string(FILE *out, const char *text, size_t length) {
    fputc('"', out);
    for (size_t i = 0; i < length; i++) {
        unsigned char c = (unsigned char)text[i];
        if (c == '"' || c == '\\') fprintf(out, "\\%c", c);
        else if (c == '\n') fputs("\\n", out);
        else if (c == '\r') fputs("\\r", out);
        else if (c == '\t') fputs("\\t", out);
        else if (c < 0x20) fprintf(out, "\\u%04x", c);
        else fputc(c, out);
    }
    fputc('"', out);
}

static void write_result(FILE *out, const char *name, bool failed) {
    fputs("{\"name\":", out);
    write_json_string(out, name ? name : "", name ? strlen(name) : 0);
    fprintf(out, ",\"status\":\"%s\",\"message\":", failed ? "failed" : "passed");
    write_json_string(out, failure_text ? failure_text : "", failure_len);
    fputs("}\n", out);
}

void ray_test_run(const char *name, int64_t (*run)(void)) {
    if (!test_allowed(name)) return;
    ray_test_begin(name);
    jmp_buf back;
    if (setjmp(back)) {
        if (test_json()) {
            current_failed = true;
            add_failure("test", "panicked", 8);
        } else {
            fail_header("test");
            puts("panicked");
        }
    } else {
        ray_recovery = &back;
        run();
    }
    ray_recovery = 0;
    ray_substitutes_reset();
    ray_test_end();
}

void ray_test_end(void) {
    char line[1024];
    const char *sample = current_failed ? ray_sample_used(line, sizeof line) : 0;
    if (sample && test_json()) add_failure("test", sample, strlen(sample));
    else if (sample) printf("       %s\n", sample);
    ray_sample_end();
    if (current_failed) failed++;
    else passed++;
    const char *path = test_report_file();
    if (path) {
        FILE *out = fopen(path, "a");
        if (out) {
            write_result(out, current, current_failed);
            fclose(out);
        }
    } else if (current_failed) {
        /* The human report was already written while the test ran. */
    } else {
        printf("ok     %s\n", current);
    }
    const char *results = test_results_file();
    if (results && !(path && strcmp(results, path) == 0)) {
        FILE *out = fopen(results, "a");
        if (out) {
            write_result(out, current, current_failed);
            fclose(out);
        }
    }
}

int ray_test_summary(void) {
    if (!test_report_file()) printf("\n%d passed, %d failed\n", passed, failed);
    return failed ? 1 : 0;
}

Val ray_error(const char *message, Val *error) {
    Val out = ray_record(1);
    PTR(Record, out)->fields[0] = ray_cstring(message);
    *error = out;
    return 0;
}

Val ray_status_error(const char *message, Val *error) {
    Val out = ray_record(2);
    PTR(Record, out)->fields[0] = 0;
    PTR(Record, out)->fields[1] = ray_cstring(message);
    *error = out;
    return 0;
}
