/* Panics, unhandled errors and test results. */
#include <stdio.h>
#include <stdlib.h>
#include "ray.h"

_Thread_local jmp_buf *ray_recovery;

_Noreturn void ray_panic(const char *message, const char *at) {
    fflush(stdout);
    fprintf(stderr, "panic: %s%s%s\n", message, *at ? " at " : "", at);
    if (ray_recovery) longjmp(*ray_recovery, 1);
    _Exit(101);
}

static void print_value(FILE *out, Val v, const RayType *t) {
    Val text = ray_show(v, t);
    fwrite(PTR(Text, text)->data, 1, (size_t)PTR(Text, text)->len, out);
    ray_release(text, &ray_type_text);
}

void ray_print(Val text) {
    fwrite(PTR(Text, text)->data, 1, (size_t)PTR(Text, text)->len, stdout);
    fputc('\n', stdout);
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

void ray_test_begin(const char *name) {
    current = name;
    current_failed = false;
}

static void fail_header(const char *at) {
    fflush(stdout);
    if (!current_failed) printf("FAIL   %s\n", current);
    current_failed = true;
    printf("       %s: ", at);
}

void ray_test_fail(const char *message, const char *at) {
    fail_header(at);
    printf("%s\n", message);
}

void ray_test_error(Val error, const RayType *t, const char *at) {
    fail_header(at);
    fputs("unhandled error: ", stdout);
    print_value(stdout, error, t);
    fputc('\n', stdout);
    ray_release(error, t);
}

void ray_test_end(void);

void ray_test_run(const char *name, int64_t (*run)(void)) {
    ray_test_begin(name);
    jmp_buf back;
    if (setjmp(back)) {
        fail_header("test");
        puts("panicked");
    } else {
        ray_recovery = &back;
        run();
    }
    ray_recovery = 0;
    ray_test_end();
}

void ray_test_end(void) {
    if (current_failed) failed++;
    else { passed++; printf("ok     %s\n", current); }
}

int ray_test_summary(void) {
    printf("\n%d passed, %d failed\n", passed, failed);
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
