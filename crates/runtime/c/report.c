/* Panics, unhandled errors and test results. */
#include <stdio.h>
#include <stdlib.h>
#include "rose.h"

_Thread_local jmp_buf *rose_recovery;

_Noreturn void rose_panic(const char *message, const char *at) {
    fflush(stdout);
    fprintf(stderr, "panic: %s%s%s\n", message, *at ? " at " : "", at);
    if (rose_recovery) longjmp(*rose_recovery, 1);
    _Exit(101);
}

static void print_value(FILE *out, Val v, const RoseType *t) {
    Val text = rose_show(v, t);
    fwrite(PTR(Text, text)->data, 1, (size_t)PTR(Text, text)->len, out);
    rose_release(text, &rose_type_text);
}

void rose_print(Val text) {
    fwrite(PTR(Text, text)->data, 1, (size_t)PTR(Text, text)->len, stdout);
    fputc('\n', stdout);
}

void rose_unhandled(Val error, const RoseType *t) {
    fflush(stdout);
    fputs("error: ", stderr);
    print_value(stderr, error, t);
    fputc('\n', stderr);
    rose_release(error, t);
    exit(1);
}

static int passed, failed;
static bool current_failed;
static const char *current;

void rose_test_begin(const char *name) {
    current = name;
    current_failed = false;
}

static void fail_header(const char *at) {
    fflush(stdout);
    if (!current_failed) printf("FAIL   %s\n", current);
    current_failed = true;
    printf("       %s: ", at);
}

void rose_test_fail(const char *message, const char *at) {
    fail_header(at);
    printf("%s\n", message);
}

void rose_test_error(Val error, const RoseType *t, const char *at) {
    fail_header(at);
    fputs("unhandled error: ", stdout);
    print_value(stdout, error, t);
    fputc('\n', stdout);
    rose_release(error, t);
}

void rose_test_end(void);

void rose_test_run(const char *name, int64_t (*run)(void)) {
    rose_test_begin(name);
    jmp_buf back;
    if (setjmp(back)) {
        fail_header("test");
        puts("panicked");
    } else {
        rose_recovery = &back;
        run();
    }
    rose_recovery = 0;
    rose_test_end();
}

void rose_test_end(void) {
    if (current_failed) failed++;
    else { passed++; printf("ok     %s\n", current); }
}

int rose_test_summary(void) {
    printf("\n%d passed, %d failed\n", passed, failed);
    return failed ? 1 : 0;
}

Val rose_error(const char *message, Val *error) {
    Val out = rose_record(1);
    PTR(Record, out)->fields[0] = rose_cstring(message);
    *error = out;
    return 0;
}

Val rose_status_error(const char *message, Val *error) {
    Val out = rose_record(2);
    PTR(Record, out)->fields[0] = 0;
    PTR(Record, out)->fields[1] = rose_cstring(message);
    *error = out;
    return 0;
}
