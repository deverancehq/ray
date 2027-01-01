/* Panics, unhandled errors and test results. */
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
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

/* Releases every owned slot of the frames above `until`: 0 is all of them. */
void ray_unwind(RayFrame *until) {
    while (ray_frames != until) {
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

bool ray_panic_captured;

_Noreturn void ray_panic(const char *message, const char *at) {
    fflush(stdout);
    /* A test reports it with the rest of what it found. */
    if (ray_panic_captured) ray_diagnose_panic(message, at);
    else fprintf(stderr, "panic: %s%s%s\n", message, *at ? " at " : "", at);
    ray_unwind(0);
    if (ray_recovery) longjmp(*ray_recovery, 1);
    ray_leave_system();
    _Exit(101);
}

_Noreturn void ray_permission_denied(const char *permission, const char *what, const char *value, const char *at) {
    fflush(stdout);
    fprintf(stderr, "error[permission]: no permission to %s `%.400s`\n", what, value);
    fprintf(stderr, " --> %s\n", *at ? at : "run time");
    fprintf(stderr, "  = note: the caller only granted `%s` with a fixed target\n", permission);
    fprintf(stderr, "  = help: widen the `uses %s(...)` permission in the calling signature\n", permission);
    ray_leave_system();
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

void ray_test_mark_failed(void) { current_failed = true; }

bool ray_test_failed(void) { return current_failed; }

static void begin(const char *name) {
    ray_sample_begin();
    current = name;
    current_failed = false;
    ray_diagnose_reset();
}

void ray_test_error(Val error, const RayType *t, const char *path, int64_t line, int64_t column, int64_t length) {
    Val text = ray_show(error, t);
    Buffer message = {0};
    ray_buffer_str(&message, "unhandled error: ");
    ray_buffer_add(&message, PTR(Text, text)->data, (size_t)PTR(Text, text)->len);
    ray_diagnose(message.data, path, line, column, length);
    ray_free(message.data);
    ray_release(text, &ray_type_text);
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

/* What a benchmark measured, in nanoseconds for each run of its body. */
static struct {
    uint64_t iterations;
    int samples;
    double min, median, mean;
} timing;

static void write_result(FILE *out, const char *name, bool failed) {
    fputs("{\"name\":", out);
    write_json_string(out, name ? name : "", name ? strlen(name) : 0);
    fprintf(out, ",\"status\":\"%s\",\"message\":", failed ? "failed" : "passed");
    size_t length;
    const char *text = ray_diagnose_text(&length);
    write_json_string(out, text, length);
    if (timing.samples) {
        fprintf(out, ",\"iterations\":%llu,\"samples\":%d,\"min_ns\":%.1f,\"median_ns\":%.1f,\"mean_ns\":%.1f",
                (unsigned long long)timing.iterations, timing.samples, timing.min, timing.median, timing.mean);
    }
    fputs("}\n", out);
}

static char deadline_message[1024];

static void expired(int signal_number) {
    (void)signal_number;
    ray_leave_system();
    const char *path = test_report_file();
    int out = path ? open(path, O_WRONLY | O_APPEND | O_CREAT, 0644) : 1;
    if (out >= 0 && write(out, deadline_message, strlen(deadline_message)) < 0) _exit(1);
    _exit(1);
}

/* A test that does not end takes the run with it, saying which it was. A null
 * name calls it off. */
static void deadline(const char *name) {
    alarm(0);
    if (!name) return;
    const char *set = getenv("RAY_TEST_TIMEOUT");
    unsigned seconds = set ? (unsigned)strtoul(set, 0, 10) : 60;
    if (!seconds) return;
    char plain[256];
    size_t n = 0;
    const char *what = *name == 2 ? "benchmark" : "test";
    if (*name == 2) name++;
    for (const char *c = name; *c && n + 1 < sizeof plain; c++) plain[n++] = *c == '"' || *c == '\\' ? ' ' : *c;
    plain[n] = 0;
    const char *format = test_report_file()
        ? "{\"name\":\"%s\",\"status\":\"failed\",\"message\":\"error: the %s ran for more than %u s\"}\n"
        : ray_paint("x")[0]
          ? "\x1b[1;31mFAIL\x1b[0m   %s\n       \x1b[1;31merror\x1b[0m\x1b[1m: the test ran for more than %u s\x1b[0m\n"
          "         = the run stops here; `rayline test --timeout n` changes the limit\n"
          : "FAIL   %s\n       error: the test ran for more than %u s\n"
          "         = the run stops here; `rayline test --timeout n` changes the limit\n";
    if (test_report_file()) snprintf(deadline_message, sizeof deadline_message, format, plain, what, seconds);
    else snprintf(deadline_message, sizeof deadline_message, format, plain, seconds);
    signal(SIGALRM, expired);
    alarm(seconds);
}

/* One run of the body; a panic ends it and is part of what it found. */
static void attempt(int64_t (*run)(void)) {
    jmp_buf back;
    if (!setjmp(back)) {
        ray_recovery = &back;
        ray_panic_captured = true;
        run();
    }
    ray_panic_captured = false;
    ray_recovery = 0;
    ray_substitutes_reset();
}

/* A test with parameters that failed is tried with ever larger small values,
 * so that what is shown is as little as fails. */
static void shrink(int64_t (*run)(void)) {
    enum { SIZES = 12, TRIES = 40 };
    char first[1024], line[1024];
    if (!ray_sample_used(first, sizeof first)) return;
    Buffer kept = ray_diagnose_take();
    for (int size = 0; size < SIZES; size++) {
        for (int i = 0; i < TRIES; i++) {
            current_failed = false;
            ray_sample_small(size, i);
            attempt(run);
            if (current_failed && ray_sample_used(line, sizeof line)) {
                ray_free(kept.data);
                ray_test_remark(line);
                return;
            }
            ray_diagnose_reset();
        }
    }
    current_failed = true;
    ray_sample_restore(first);
    ray_diagnose_put(kept);
}

static uint64_t now_ns(void) {
    struct timespec at;
    clock_gettime(CLOCK_MONOTONIC, &at);
    return (uint64_t)at.tv_sec * 1000000000u + (uint64_t)at.tv_nsec;
}

/* The time of `times` runs of the body, which stop at the first that fails. */
static uint64_t timed(int64_t (*run)(void), uint64_t times) {
    jmp_buf back;
    uint64_t from = now_ns();
    if (!setjmp(back)) {
        ray_recovery = &back;
        ray_panic_captured = true;
        for (uint64_t i = 0; i < times && !current_failed; i++) {
            run();
            ray_substitutes_reset();
        }
    }
    ray_panic_captured = false;
    ray_recovery = 0;
    ray_substitutes_reset();
    return now_ns() - from;
}

static int ascending(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

/* Runs are grouped so that a sample takes 10 ms, far above what the clock can
 * tell apart; then samples are taken for a second, between 5 and 100. */
static void measure(int64_t (*run)(void)) {
    enum { FEWEST = 5, MOST = 100 };
    uint64_t times = 1, took = timed(run, times);
    while (!current_failed && took < 10000000u && times < (1u << 30)) {
        times *= took < 1000000u ? 10 : 2;
        took = timed(run, times);
    }
    double samples[MOST], sum = 0;
    int count = 0;
    for (uint64_t total = 0; !current_failed && count < MOST && (count < FEWEST || total < 1000000000u); count++) {
        took = timed(run, times);
        total += took;
        samples[count] = (double)took / (double)times;
        sum += samples[count];
    }
    if (current_failed || !count) return;
    qsort(samples, (size_t)count, sizeof *samples, ascending);
    timing.iterations = times;
    timing.samples = count;
    timing.min = samples[0];
    timing.median = count % 2 ? samples[count / 2] : (samples[count / 2 - 1] + samples[count / 2]) / 2;
    timing.mean = sum / count;
}

void ray_test_run(const char *name, int64_t (*run)(void)) {
    /* `\2` starts the name of a benchmark; `rayline bench` runs only those. */
    bool benchmark = name[0] == 2;
    if (benchmark != (getenv("RAY_BENCH") != 0) || !test_allowed(name)) return;
    begin(name);
    deadline(name);
    timing.samples = 0;
    if (benchmark) {
        measure(run);
    } else {
        attempt(run);
        if (current_failed) shrink(run);
    }
    deadline(0);
    ray_test_end();
}

/* The human report: every line of the diagnostics, under the name. */
static void print_failure(void) {
    size_t length;
    const char *text = ray_diagnose_text(&length);
    printf("%sFAIL%s   %s\n", ray_paint("\x1b[1;31m"), ray_paint("\x1b[0m"), current);
    for (size_t at = 0; at < length;) {
        const char *end = memchr(text + at, '\n', length - at);
        size_t n = end ? (size_t)(end - text - at) : length - at;
        printf("       %.*s\n", (int)n, text + at);
        at += n + 1;
    }
}

void ray_test_end(void) {
    char line[1024];
    if (current_failed && ray_sample_used(line, sizeof line)) ray_diagnose_footer(line);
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
        print_failure();
    } else {
        printf("%sok%s     %s\n", ray_paint("\x1b[32m"), ray_paint("\x1b[0m"), current);
    }
    const char *results = test_results_file();
    if (results && !(path && strcmp(results, path) == 0)) {
        FILE *out = fopen(results, "a");
        if (out) {
            write_result(out, current, current_failed);
            fclose(out);
        }
    }
    fflush(stdout);
    ray_sample_end();
    ray_diagnose_reset();
}

/* Lines of a `rayline test --coverage` build; other programs have none. */
typedef struct {
    const char *path;
    int64_t line;
    const unsigned char *hit;
} Covered;
extern const Covered __start_ray_cov[] __attribute__((weak));
extern const Covered __stop_ray_cov[] __attribute__((weak));

static void write_coverage(void) {
    const char *path = getenv("RAY_TEST_COVERAGE");
    if (!path) return;
    FILE *out = fopen(path, "w");
    if (!out) return;
    for (const Covered *at = __start_ray_cov; at < __stop_ray_cov; at++) {
        fprintf(out, "%d %lld %s\n", *at->hit != 0, (long long)at->line, at->path);
    }
    fclose(out);
}

int ray_test_summary(void) {
    write_coverage();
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
