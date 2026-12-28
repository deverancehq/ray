/* Files, environment, processes, clock and randomness.
 * Failing operations store an error record in `*error` and return 0. */
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <malloc.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "rose.h"

extern char **environ;

#define CANCELLED "cancelled: another task failed"
#define BYTES(v) PTR(Text, v)->data

static Val file_error(Val path, const char *message, Val *error) {
    Val out = rose_record(2);
    rose_retain(path);
    PTR(Record, out)->fields[0] = path;
    PTR(Record, out)->fields[1] = rose_cstring(message);
    *error = out;
    return 0;
}

/* A path with an embedded NUL would silently name another file. */
static const char *path_of(Val path) {
    return strlen(BYTES(path)) == (size_t)PTR(Text, path)->len ? BYTES(path) : "";
}

/* The path with links and `..` resolved; what does not exist yet is taken as
 * written. */
static int resolve(const char *path, char out[PATH_MAX]) {
    char head[PATH_MAX], tail[PATH_MAX] = "";
    if (!*path || strlen(path) >= PATH_MAX) return 0;
    strcpy(head, path);
    while (!realpath(head, out)) {
        struct stat info;
        /* A dangling link could lead anywhere. */
        if (errno != ENOENT || lstat(head, &info) == 0) return 0;
        char *slash = strrchr(head, '/');
        const char *last = slash ? slash + 1 : head;
        if (!strcmp(last, "..")) return 0;
        char joined[PATH_MAX];
        if (snprintf(joined, sizeof joined, "/%s%s", last, tail) >= PATH_MAX) return 0;
        if (strcmp(last, ".") && *last) strcpy(tail, joined);
        if (!slash) strcpy(head, ".");
        else if (slash == head) head[1] = 0;
        else *slash = 0;
    }
    size_t length = strlen(out);
    if (length + strlen(tail) >= PATH_MAX) return 0;
    strcpy(out + length, out[length - 1] == '/' && *tail ? tail + 1 : tail);
    return 1;
}

static _Noreturn void refuse(const char *what, const char *value, const char *at) {
    char message[512];
    snprintf(message, sizeof message, "no permission to %s `%.400s`", what, value);
    rose_panic(message, at);
}

void rose_guard_path(Val path, const char **allowed, long count, const char *at) {
    char wanted[PATH_MAX], root[PATH_MAX], pattern[PATH_MAX];
    if (resolve(path_of(path), wanted)) {
        for (long i = 0; i < count; i++) {
            size_t length = strlen(allowed[i]);
            if (length >= PATH_MAX) continue;
            strcpy(pattern, allowed[i]);
            if (length >= 3 && !strcmp(pattern + length - 3, "/**")) pattern[length - 3] = 0;
            if (!resolve(pattern, root)) continue;
            size_t n = strlen(root);
            if (!strncmp(wanted, root, n) && (!wanted[n] || wanted[n] == '/' || root[n - 1] == '/')) return;
        }
    }
    refuse("use the file", BYTES(path), at);
}

void rose_guard_program(Val program, const char **allowed, long count, const char *at) {
    for (long i = 0; i < count; i++)
        if (!strcmp(path_of(program), allowed[i])) return;
    refuse("run", BYTES(program), at);
}

Val rose_files_read(Val path, Val *error) {
    if (rose_cancelled()) return file_error(path, CANCELLED, error);
    FILE *f = fopen(path_of(path), "rb");
    if (!f) return file_error(path, strerror(errno), error);
    Buffer b = {0};
    char chunk[65536];
    size_t n;
    while ((n = fread(chunk, 1, sizeof chunk, f)) > 0) rose_buffer_add(&b, chunk, n);
    int failed = ferror(f);
    int code = errno;
    fclose(f);
    if (failed) {
        rose_free(b.data);
        return file_error(path, strerror(code), error);
    }
    return rose_buffer_text(&b);
}

Val rose_files_write(Val path, Val content, Val *error) {
    if (rose_cancelled()) return file_error(path, CANCELLED, error);
    FILE *f = fopen(path_of(path), "wb");
    if (!f) return file_error(path, strerror(errno), error);
    size_t len = (size_t)PTR(Text, content)->len;
    size_t written = fwrite(BYTES(content), 1, len, f);
    if (fclose(f) || written != len) return file_error(path, strerror(errno), error);
    return 0;
}

int64_t rose_files_exists(Val path) {
    struct stat s;
    return stat(path_of(path), &s) == 0;
}

Val rose_files_remove(Val path, Val *error) {
    if (remove(path_of(path))) return file_error(path, strerror(errno), error);
    return 0;
}

static int compare_names(const void *a, const void *b) { return strcmp(BYTES(*(const Val *)a), BYTES(*(const Val *)b)); }

Val rose_files_list(Val path, Val *error) {
    DIR *d = opendir(path_of(path));
    if (!d) return file_error(path, strerror(errno), error);
    Val out = rose_list_new(0);
    for (struct dirent *entry; (entry = readdir(d));)
        if (strcmp(entry->d_name, ".") && strcmp(entry->d_name, "..")) rose_list_push(out, rose_cstring(entry->d_name));
    closedir(d);
    List *l = PTR(List, out);
    if (l->len) qsort(l->items, (size_t)l->len, sizeof(Val), compare_names);
    return out;
}

Val rose_environment_get(Val name) {
    const char *value = strlen(BYTES(name)) == (size_t)PTR(Text, name)->len ? getenv(BYTES(name)) : 0;
    return value ? rose_box(rose_cstring(value)) : 0;
}

static int program_argc;
static char **program_argv;

/* Programs that build and drop large structures over and over would otherwise
 * hand the memory back to the system and fault it in again every time. */
static void keep_freed_memory(void) {
#ifdef __GLIBC__
    mallopt(M_TOP_PAD, 32 << 20);
    mallopt(M_TRIM_THRESHOLD, 64 << 20);
    mallopt(M_MMAP_THRESHOLD, 32 << 20);
#endif
}

/* A crash in a Rose program is almost always recursion that went too deep:
 * say so instead of dying in silence. */
static void crashed(int signal) {
    static const char message[] = "panic: the program crashed: recursion that is too deep, or a fault in Roseline itself\n";
    ssize_t written = write(2, message, sizeof message - 1);
    (void)written;
    (void)signal;
    _Exit(101);
}

/* The handler needs its own stack: the normal one is what ran out. Once per
 * thread. */
void rose_guard_stack(void) {
    static _Thread_local char stack[64 * 1024];
    /* A sanitizer brings its own and frees it when the thread ends: putting
     * this one in its place would make it free memory it never mapped. */
    stack_t current;
    if (!sigaltstack(0, &current) && !(current.ss_flags & SS_DISABLE)) return;
    stack_t alternate = { .ss_sp = stack, .ss_size = sizeof stack };
    sigaltstack(&alternate, 0);
}

static void report_crashes(void) {
    rose_guard_stack();
    struct sigaction current;
    /* Leave a sanitizer's handler in place. */
    if (sigaction(SIGSEGV, 0, &current) || current.sa_handler != SIG_DFL) return;
    struct sigaction handler = { .sa_handler = crashed, .sa_flags = SA_ONSTACK };
    sigaction(SIGSEGV, &handler, 0);
}

void rose_init(int argc, char **argv) {
    keep_freed_memory();
    report_crashes();
    program_argc = argc;
    program_argv = argv;
    atexit(rose_leak_report);
}

Val rose_process_arguments(void) {
    Val out = rose_list_new(0);
    for (int i = 1; i < program_argc; i++) rose_list_push(out, rose_cstring(program_argv[i]));
    return out;
}

Val rose_process_exit(int64_t status) {
    fflush(stdout);
    _Exit((int)status);
}

/* Runs a program directly, without a shell, capturing both outputs. */
Val rose_process_run(Val program, Val arguments, Val *error) {
    if (rose_cancelled()) return rose_error(CANCELLED, error);
    List *list = PTR(List, arguments);
    char **argv = rose_alloc((size_t)(list->len + 2) * sizeof *argv);
    bool cut = strlen(BYTES(program)) != (size_t)PTR(Text, program)->len;
    for (int64_t i = 0; i < list->len; i++) cut = cut || strlen(BYTES(list->items[i])) != (size_t)PTR(Text, list->items[i])->len;
    if (cut) {
        rose_free(argv);
        return rose_error("a program name or argument holds a NUL character", error);
    }
    argv[0] = BYTES(program);
    for (int64_t i = 0; i < list->len; i++) argv[i + 1] = BYTES(list->items[i]);
    int out[2], err[2];
    if (pipe2(out, O_CLOEXEC)) { rose_free(argv); return rose_error(strerror(errno), error); }
    if (pipe2(err, O_CLOEXEC)) { close(out[0]); close(out[1]); rose_free(argv); return rose_error(strerror(errno), error); }
    posix_spawn_file_actions_t actions;
    posix_spawn_file_actions_init(&actions);
    posix_spawn_file_actions_adddup2(&actions, out[1], 1);
    posix_spawn_file_actions_adddup2(&actions, err[1], 2);
    posix_spawn_file_actions_addclose(&actions, out[0]);
    posix_spawn_file_actions_addclose(&actions, err[0]);
    posix_spawn_file_actions_addclose(&actions, out[1]);
    posix_spawn_file_actions_addclose(&actions, err[1]);
    pid_t pid;
    fflush(stdout);
    /* A server ignores SIGPIPE; the programs it runs must not inherit that. */
    posix_spawnattr_t attributes;
    posix_spawnattr_init(&attributes);
    sigset_t defaults;
    sigemptyset(&defaults);
    sigaddset(&defaults, SIGPIPE);
    posix_spawnattr_setsigdefault(&attributes, &defaults);
    posix_spawnattr_setflags(&attributes, POSIX_SPAWN_SETSIGDEF);
    int code = posix_spawnp(&pid, argv[0], &actions, &attributes, argv, environ);
    posix_spawnattr_destroy(&attributes);
    posix_spawn_file_actions_destroy(&actions);
    close(out[1]);
    close(err[1]);
    rose_free(argv);
    if (code) { close(out[0]); close(err[0]); return rose_error(strerror(code), error); }

    Buffer captured[2] = {{0}};
    struct pollfd fds[2] = { { out[0], POLLIN, 0 }, { err[0], POLLIN, 0 } };
    bool stopped = false;
    for (int open_streams = 2; open_streams > 0;) {
        if (rose_cancelled()) {
            stopped = true;
            kill(pid, SIGKILL);
            break;
        }
        if (poll(fds, 2, 50) < 0 && errno != EINTR) break;
        for (int i = 0; i < 2; i++) {
            if (fds[i].fd < 0 || !(fds[i].revents & (POLLIN | POLLHUP | POLLERR))) continue;
            char chunk[65536];
            ssize_t n = read(fds[i].fd, chunk, sizeof chunk);
            if (n > 0) rose_buffer_add(&captured[i], chunk, (size_t)n);
            else { fds[i].fd = -1; open_streams--; }
        }
    }
    close(out[0]);
    close(err[0]);
    int status = 0;
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
    if (stopped) {
        rose_free(captured[0].data);
        rose_free(captured[1].data);
        return rose_error(CANCELLED, error);
    }
    Val result = rose_record(3);
    PTR(Record, result)->fields[0] = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
    PTR(Record, result)->fields[1] = rose_buffer_text(&captured[0]);
    PTR(Record, result)->fields[2] = rose_buffer_text(&captured[1]);
    return result;
}

int64_t rose_time_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* Sleeps in slices so that a cancelled task wakes up. */
Val rose_time_sleep(int64_t milliseconds) {
    while (milliseconds > 0 && !rose_cancelled()) {
        int64_t slice = milliseconds < 20 ? milliseconds : 20;
        struct timespec t = { 0, (long)slice * 1000000 };
        nanosleep(&t, 0);
        milliseconds -= slice;
    }
    return 0;
}

/* Uniform in [minimum, maximum]. */
int64_t rose_random_integer(int64_t minimum, int64_t maximum) {
    if (maximum < minimum) rose_panic("`random.integer`: the minimum exceeds the maximum", "");
    uint64_t span = (uint64_t)maximum - (uint64_t)minimum + 1;
    uint64_t limit = span ? UINT64_MAX - UINT64_MAX % span : 0;
    uint64_t r;
    do {
        if (getrandom(&r, sizeof r, 0) != sizeof r) rose_panic("no randomness available", "");
    } while (span && r >= limit);
    return (int64_t)((uint64_t)minimum + (span ? r % span : r));
}

/* One line of standard input without its ending; `none` at the end. */
Val rose_process_readLine(void) {
    fflush(stdout);
    char *line = 0;
    size_t capacity = 0;
    ssize_t n = getline(&line, &capacity, stdin);
    if (n < 0) {
        free(line);
        return 0;
    }
    if (n && line[n - 1] == '\n') n--;
    if (n && line[n - 1] == '\r') n--;
    Val out = rose_box(rose_text(line, n));
    free(line);
    return out;
}

Val rose_process_printError(Val message) {
    fflush(stdout);
    fwrite(BYTES(message), 1, (size_t)PTR(Text, message)->len, stderr);
    fputc('\n', stderr);
    return 0;
}

Val rose_files_readBytes(Val path, Val *error) { return rose_files_read(path, error); }

static Val put(Val path, Val content, const char *mode, Val *error) {
    if (rose_cancelled()) return file_error(path, CANCELLED, error);
    FILE *f = fopen(path_of(path), mode);
    if (!f) return file_error(path, strerror(errno), error);
    size_t len = (size_t)PTR(Text, content)->len;
    size_t written = fwrite(BYTES(content), 1, len, f);
    if (fclose(f) || written != len) return file_error(path, strerror(errno), error);
    return 0;
}

Val rose_files_writeBytes(Val path, Val content, Val *error) { return put(path, content, "wb", error); }

Val rose_files_append(Val path, Val content, Val *error) { return put(path, content, "ab", error); }

int64_t rose_files_isDirectory(Val path) {
    struct stat s;
    return stat(path_of(path), &s) == 0 && S_ISDIR(s.st_mode);
}

Val rose_files_createDirectory(Val path, Val *error) {
    const char *whole = path_of(path);
    size_t n = strlen(whole);
    if (!n) return file_error(path, "invalid path", error);
    char *partial = rose_alloc(n + 1);
    memcpy(partial, whole, n + 1);
    for (size_t i = 1; i <= n; i++) {
        if (partial[i] != '/' && partial[i]) continue;
        char kept = partial[i];
        partial[i] = 0;
        if (mkdir(partial, 0777) && errno != EEXIST) {
            rose_free(partial);
            return file_error(path, strerror(errno), error);
        }
        partial[i] = kept;
    }
    rose_free(partial);
    return rose_files_isDirectory(path) ? 0 : file_error(path, "not a directory", error);
}

/* 53 random bits: every value a double between 0 and 1 can hold evenly. */
Val rose_random_float(void) {
    uint64_t r;
    if (getrandom(&r, sizeof r, 0) != sizeof r) rose_panic("no randomness available", "");
    double d = (double)(r >> 11) * (1.0 / 9007199254740992.0);
    Val bits;
    memcpy(&bits, &d, 8);
    return bits;
}
