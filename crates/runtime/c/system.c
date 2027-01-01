/* Files, environment, processes, clock and randomness.
 * Failing operations store an error record in `*error` and return 0. */
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <malloc.h>
#include <poll.h>
#include <pthread.h>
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
#include "ray.h"

extern char **environ;

#define CANCELLED "cancelled: another task failed"
#define BYTES(v) PTR(Text, v)->data

Val ray_file_error(Val path, const char *message, Val *error) {
    Val out = ray_record(2);
    ray_retain(path);
    PTR(Record, out)->fields[0] = path;
    PTR(Record, out)->fields[1] = ray_cstring(message);
    *error = out;
    return 0;
}

/* A path with an embedded NUL would silently name another file. */
static const char *path_of(Val path) {
    if (strlen(BYTES(path)) != (size_t)PTR(Text, path)->len) return "";
    ray_confine_path(BYTES(path));
    return BYTES(path);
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

static _Noreturn void refuse(const char *permission, const char *what, const char *value, const char *at) {
    ray_permission_denied(permission, what, value, at);
}

static bool path_within(const char *wanted, const char *allowed) {
    char pattern[PATH_MAX], root[PATH_MAX];
    size_t length = strlen(allowed);
    if (length >= PATH_MAX) return false;
    strcpy(pattern, allowed);
    if (length >= 3 && !strcmp(pattern + length - 3, "/**")) pattern[length - 3] = 0;
    if (!resolve(pattern, root)) return false;
    size_t n = strlen(root);
    return !strncmp(wanted, root, n) && (!wanted[n] || wanted[n] == '/' || root[n - 1] == '/');
}

/* The fd opened by the permission check is reused by the actual operation, so
 * a symlink swapped between the two cannot escape the allowed path. */
typedef struct {
    char *path;
    int fd;
    char *resolved;
} GuardedFd;
#define GUARDED_MAX 16
static _Thread_local GuardedFd guarded[GUARDED_MAX];
static _Thread_local int guarded_count;

static void cache_guarded(const char *path, int fd, const char *resolved) {
    for (int i = 0; i < guarded_count; i++) {
        if (!strcmp(guarded[i].path, path)) {
            if (guarded[i].fd >= 0) close(guarded[i].fd);
            free(guarded[i].path);
            free(guarded[i].resolved);
            guarded[i].fd = fd;
            guarded[i].path = strdup(path);
            guarded[i].resolved = strdup(resolved);
            return;
        }
    }
    if (guarded_count == GUARDED_MAX) {
        if (guarded[0].fd >= 0) close(guarded[0].fd);
        free(guarded[0].path);
        free(guarded[0].resolved);
        guarded_count--;
        memmove(guarded, guarded + 1, (size_t)guarded_count * sizeof *guarded);
    }
    guarded[guarded_count++] = (GuardedFd){ strdup(path), fd, strdup(resolved) };
}

/* -1 when nothing was guarded; -2 with only a resolved path; otherwise an fd. */
static int take_guarded(const char *path, char *proc, size_t proc_size, char *resolved, size_t resolved_size) {
    for (int i = 0; i < guarded_count; i++) {
        if (strcmp(guarded[i].path, path)) continue;
        int fd = guarded[i].fd;
        if (fd >= 0) snprintf(proc, proc_size, "/proc/self/fd/%d", fd);
        snprintf(resolved, resolved_size, "%s", guarded[i].resolved);
        free(guarded[i].path);
        free(guarded[i].resolved);
        guarded[i] = guarded[--guarded_count];
        return fd >= 0 ? fd : -2;
    }
    return -1;
}

const char *ray_use_path(Val path, int *held, char *buffer, size_t size) {
    char resolved[PATH_MAX];
    int g = take_guarded(path_of(path), buffer, size, resolved, sizeof resolved);
    *held = g >= 0 ? g : -1;
    if (g >= 0) return buffer;          /* /proc/self/fd/N */
    if (g == -2) return path_of(path);  /* fall back, but already checked */
    return path_of(path);
}

void ray_guard_path(Val path, const char **allowed, long count, const char *at) {
    const char *written = path_of(path);
    char resolved[PATH_MAX], proc[64];
    int fd = open(written, O_PATH | O_CLOEXEC);
    bool ok = false;
    if (fd >= 0) {
        snprintf(proc, sizeof proc, "/proc/self/fd/%d", fd);
        ssize_t n = readlink(proc, resolved, sizeof resolved - 1);
        if (n > 0) {
            resolved[n] = 0;
            for (long i = 0; i < count && !ok; i++)
                if (path_within(resolved, allowed[i])) ok = true;
        }
    } else if (resolve(written, resolved)) {
        for (long i = 0; i < count && !ok; i++)
            if (path_within(resolved, allowed[i])) ok = true;
    }
    if (!ok) {
        if (fd >= 0) close(fd);
        refuse("files", "use the file", BYTES(path), at);
    }
    cache_guarded(written, fd, resolved);
}

void ray_guard_program(Val program, const char **allowed, long count, const char *at) {
    for (long i = 0; i < count; i++)
        if (!strcmp(path_of(program), allowed[i])) return;
    refuse("process", "run", BYTES(program), at);
}

Val ray_files_read(Val path, Val *error) {
    if (ray_cancelled()) return ray_file_error(path, CANCELLED, error);
    char buffer[64];
    int held;
    const char *opened = ray_use_path(path, &held, buffer, sizeof buffer);
    FILE *f = fopen(opened, "rbe");
    if (held >= 0) close(held);
    if (!f) return ray_file_error(path, strerror(errno), error);
    Buffer b = {0};
    char chunk[65536];
    size_t n;
    while ((n = fread(chunk, 1, sizeof chunk, f)) > 0) ray_buffer_add(&b, chunk, n);
    int failed = ferror(f);
    int code = errno;
    fclose(f);
    if (failed) {
        ray_free(b.data);
        return ray_file_error(path, strerror(code), error);
    }
    return ray_buffer_text(&b);
}

Val ray_files_write(Val path, Val content, Val *error) {
    if (ray_cancelled()) return ray_file_error(path, CANCELLED, error);
    char buffer[64];
    int held;
    const char *opened = ray_use_path(path, &held, buffer, sizeof buffer);
    FILE *f = fopen(opened, "wbe");
    if (held >= 0) close(held);
    if (!f) return ray_file_error(path, strerror(errno), error);
    size_t len = (size_t)PTR(Text, content)->len;
    size_t written = fwrite(BYTES(content), 1, len, f);
    if (fclose(f) || written != len) return ray_file_error(path, strerror(errno), error);
    return 0;
}

int64_t ray_files_exists(Val path) {
    char buffer[64];
    char resolved[PATH_MAX];
    int g = take_guarded(path_of(path), buffer, sizeof buffer, resolved, sizeof resolved);
    struct stat s;
    int ok;
    if (g >= 0) { ok = fstat(g, &s) == 0; close(g); }
    else if (g == -2) ok = stat(resolved, &s) == 0;
    else ok = stat(path_of(path), &s) == 0;
    return ok;
}

Val ray_files_remove(Val path, Val *error) {
    char buffer[64];
    char resolved[PATH_MAX];
    int g = take_guarded(path_of(path), buffer, sizeof buffer, resolved, sizeof resolved);
    const char *target = g >= 0 || g == -2 ? resolved : path_of(path);
    int code = remove(target);
    if (g >= 0) close(g);
    if (code) return ray_file_error(path, strerror(errno), error);
    return 0;
}

static int compare_names(const void *a, const void *b) { return strcmp(BYTES(*(const Val *)a), BYTES(*(const Val *)b)); }

Val ray_files_list(Val path, Val *error) {
    char buffer[64];
    int held;
    const char *opened = ray_use_path(path, &held, buffer, sizeof buffer);
    DIR *d = opendir(opened);
    if (held >= 0) close(held);
    if (!d) return ray_file_error(path, strerror(errno), error);
    Val out = ray_list_new(0);
    for (struct dirent *entry; (entry = readdir(d));)
        if (strcmp(entry->d_name, ".") && strcmp(entry->d_name, "..")) ray_list_push(out, ray_cstring(entry->d_name));
    closedir(d);
    List *l = PTR(List, out);
    if (l->len) qsort(l->items, (size_t)l->len, sizeof(Val), compare_names);
    return out;
}

Val ray_environment_get(Val name) {
    if (strlen(BYTES(name)) != (size_t)PTR(Text, name)->len) return 0;
    const char *value;
    if (!ray_environment_faked(BYTES(name), &value)) value = getenv(BYTES(name));
    return value ? ray_box(ray_cstring(value)) : 0;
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

/* A crash in a Ray program is almost always recursion that went too deep:
 * say so instead of dying in silence. */
static void crashed(int signal) {
    static const char message[] = "panic: the program crashed: recursion that is too deep, or a fault in Rayline itself\n";
    ssize_t written = write(2, message, sizeof message - 1);
    (void)written;
    (void)signal;
    ray_leave_system();
    _Exit(101);
}

/* The handler needs its own stack: the normal one is what ran out. Once per
 * thread. */
void ray_guard_stack(void) {
    static _Thread_local char stack[64 * 1024];
    /* A sanitizer brings its own and frees it when the thread ends: putting
     * this one in its place would make it free memory it never mapped. */
    stack_t current;
    if (!sigaltstack(0, &current) && !(current.ss_flags & SS_DISABLE)) return;
    stack_t alternate = { .ss_sp = stack, .ss_size = sizeof stack };
    sigaltstack(&alternate, 0);
}

static void report_crashes(void) {
    ray_guard_stack();
    struct sigaction current;
    /* Leave a sanitizer's handler in place. */
    if (sigaction(SIGSEGV, 0, &current) || current.sa_handler != SIG_DFL) return;
    struct sigaction handler = { .sa_handler = crashed, .sa_flags = SA_ONSTACK };
    sigaction(SIGSEGV, &handler, 0);
}

void ray_init(int argc, char **argv) {
    keep_freed_memory();
    report_crashes();
    program_argc = argc;
    program_argv = argv;
    atexit(ray_leak_report);
}

Val ray_process_arguments(void) {
    Val out = ray_list_new(0);
    for (int i = 1; i < program_argc; i++) ray_list_push(out, ray_cstring(program_argv[i]));
    return out;
}

Val ray_process_exit(int64_t status) {
    fflush(stdout);
    ray_leave_system();
    _Exit((int)status);
}

/* Starts a program with these standard streams; -1 leaves that one as it is.
 * What it says when it cannot, or 0. */
const char *ray_spawn(Val program, Val arguments, int input, int output, int errors, pid_t *pid) {
    List *list = PTR(List, arguments);
    char **argv = ray_alloc((size_t)(list->len + 2) * sizeof *argv);
    bool cut = strlen(BYTES(program)) != (size_t)PTR(Text, program)->len;
    for (int64_t i = 0; i < list->len; i++) cut = cut || strlen(BYTES(list->items[i])) != (size_t)PTR(Text, list->items[i])->len;
    if (cut) {
        ray_free(argv);
        return "a program name or argument holds a NUL character";
    }
    argv[0] = BYTES(program);
    for (int64_t i = 0; i < list->len; i++) argv[i + 1] = BYTES(list->items[i]);
    posix_spawn_file_actions_t actions;
    posix_spawn_file_actions_init(&actions);
    /* Every descriptor of ours is opened with close-on-exec. */
    if (input >= 0) posix_spawn_file_actions_adddup2(&actions, input, 0);
    posix_spawn_file_actions_adddup2(&actions, output, 1);
    posix_spawn_file_actions_adddup2(&actions, errors, 2);
    fflush(stdout);
    /* A server ignores SIGPIPE; the programs it runs must not inherit that. */
    posix_spawnattr_t attributes;
    posix_spawnattr_init(&attributes);
    sigset_t defaults;
    sigemptyset(&defaults);
    sigaddset(&defaults, SIGPIPE);
    posix_spawnattr_setsigdefault(&attributes, &defaults);
    /* Nor the signals a server keeps away from its connections. */
    sigset_t mask;
    pthread_sigmask(SIG_SETMASK, 0, &mask);
    sigdelset(&mask, SIGINT);
    sigdelset(&mask, SIGTERM);
    posix_spawnattr_setsigmask(&attributes, &mask);
    posix_spawnattr_setflags(&attributes, POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK);
    int code = posix_spawnp(pid, argv[0], &actions, &attributes, argv, environ);
    posix_spawnattr_destroy(&attributes);
    posix_spawn_file_actions_destroy(&actions);
    ray_free(argv);
    return code ? strerror(code) : 0;
}

/* Runs a program directly, without a shell, capturing both outputs. */
Val ray_process_run(Val program, Val arguments, Val *error) {
    if (ray_cancelled()) return ray_error(CANCELLED, error);
    int out[2], err[2];
    if (pipe2(out, O_CLOEXEC)) return ray_error(strerror(errno), error);
    if (pipe2(err, O_CLOEXEC)) { close(out[0]); close(out[1]); return ray_error(strerror(errno), error); }
    pid_t pid;
    const char *why = ray_spawn(program, arguments, -1, out[1], err[1], &pid);
    close(out[1]);
    close(err[1]);
    if (why) { close(out[0]); close(err[0]); return ray_error(why, error); }

    Buffer captured[2] = {{0}};
    struct pollfd fds[2] = { { out[0], POLLIN, 0 }, { err[0], POLLIN, 0 } };
    bool stopped = false;
    for (int open_streams = 2; open_streams > 0;) {
        if (ray_cancelled()) {
            stopped = true;
            kill(pid, SIGKILL);
            break;
        }
        if (poll(fds, 2, 50) < 0 && errno != EINTR) break;
        for (int i = 0; i < 2; i++) {
            if (fds[i].fd < 0 || !(fds[i].revents & (POLLIN | POLLHUP | POLLERR))) continue;
            char chunk[65536];
            ssize_t n = read(fds[i].fd, chunk, sizeof chunk);
            if (n > 0) ray_buffer_add(&captured[i], chunk, (size_t)n);
            else { fds[i].fd = -1; open_streams--; }
        }
    }
    close(out[0]);
    close(err[0]);
    int status = 0;
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
    if (stopped) {
        ray_free(captured[0].data);
        ray_free(captured[1].data);
        return ray_error(CANCELLED, error);
    }
    Val result = ray_record(3);
    PTR(Record, result)->fields[0] = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
    PTR(Record, result)->fields[1] = ray_buffer_text(&captured[0]);
    PTR(Record, result)->fields[2] = ray_buffer_text(&captured[1]);
    return result;
}

int64_t ray_time_now(void) {
    int64_t fixed;
    if (ray_clock_faked(&fixed)) return fixed;
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* Sleeps in slices so that a cancelled task wakes up. */
Val ray_time_sleep(int64_t milliseconds) {
    if (ray_clock_advance(milliseconds)) return 0;
    while (milliseconds > 0 && !ray_cancelled()) {
        int64_t slice = milliseconds < 20 ? milliseconds : 20;
        struct timespec t = { 0, (long)slice * 1000000 };
        nanosleep(&t, 0);
        milliseconds -= slice;
    }
    return 0;
}

/* Uniform in [minimum, maximum]. */
int64_t ray_random_integer(int64_t minimum, int64_t maximum) {
    if (maximum < minimum) ray_panic("`random.integer`: the minimum exceeds the maximum", "");
    uint64_t span = (uint64_t)maximum - (uint64_t)minimum + 1;
    uint64_t limit = span ? UINT64_MAX - UINT64_MAX % span : 0;
    uint64_t r;
    do {
        if (!ray_random_faked(&r) && getrandom(&r, sizeof r, 0) != sizeof r)
            ray_panic("no randomness available", "");
    } while (span && r >= limit);
    return (int64_t)((uint64_t)minimum + (span ? r % span : r));
}

/* One line of standard input without its ending; `none` at the end. */
Val ray_console_readLine(void) {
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
    Val out = ray_box(ray_text(line, n));
    free(line);
    return out;
}

/* FFI text bridge: copies into C and back so Ray's length-prefixed texts never
 * leak their layout into foreign code. Returned strings are copied. */
void *ray_ffi_text(Val text) {
    const Text *value = PTR(Text, text);
    char *copy = malloc((size_t)value->len + 1);
    if (!copy) ray_panic("out of memory", "");
    memcpy(copy, value->data, (size_t)value->len);
    copy[value->len] = 0;
    return copy;
}

void ray_ffi_free(void *text) { free(text); }

Val ray_ffi_read_text(const char *text) {
    if (!text) ray_panic("a foreign function returned a null Text", "");
    return ray_text(text, (int64_t)strlen(text));
}

Val ray_ffi_read_optional_text(const char *text) {
    return text ? ray_box(ray_text(text, (int64_t)strlen(text))) : 0;
}

static Val console_line(FILE *out, const char *prefix, Val text) {
    fflush(stdout);
    if (prefix) fputs(prefix, out);
    fwrite(BYTES(text), 1, (size_t)PTR(Text, text)->len, out);
    fputc('\n', out);
    return 0;
}

Val ray_console_writeText(Val text) { return console_line(stdout, 0, text); }

Val ray_console_warnText(Val text) { return console_line(stderr, "warning: ", text); }

Val ray_console_errorText(Val text) { return console_line(stderr, "error: ", text); }

Val ray_files_readBytes(Val path, Val *error) { return ray_files_read(path, error); }

static Val put(Val path, Val content, const char *mode, Val *error) {
    if (ray_cancelled()) return ray_file_error(path, CANCELLED, error);
    char buffer[64];
    int held;
    const char *opened = ray_use_path(path, &held, buffer, sizeof buffer);
    FILE *f = fopen(opened, mode);
    if (held >= 0) close(held);
    if (!f) return ray_file_error(path, strerror(errno), error);
    size_t len = (size_t)PTR(Text, content)->len;
    size_t written = fwrite(BYTES(content), 1, len, f);
    if (fclose(f) || written != len) return ray_file_error(path, strerror(errno), error);
    return 0;
}

Val ray_files_writeBytes(Val path, Val content, Val *error) { return put(path, content, "wbe", error); }

Val ray_files_append(Val path, Val content, Val *error) { return put(path, content, "abe", error); }

int64_t ray_files_isDirectory(Val path) {
    char buffer[64];
    char resolved[PATH_MAX];
    int g = take_guarded(path_of(path), buffer, sizeof buffer, resolved, sizeof resolved);
    struct stat s;
    int ok;
    if (g >= 0) { ok = fstat(g, &s) == 0; close(g); }
    else if (g == -2) ok = stat(resolved, &s) == 0;
    else ok = stat(path_of(path), &s) == 0;
    return ok && S_ISDIR(s.st_mode);
}

Val ray_files_createDirectory(Val path, Val *error) {
    char buffer[64];
    char resolved[PATH_MAX];
    int g = take_guarded(path_of(path), buffer, sizeof buffer, resolved, sizeof resolved);
    const char *whole = g >= 0 || g == -2 ? resolved : path_of(path);
    if (g >= 0) close(g);
    size_t n = strlen(whole);
    if (!n) return ray_file_error(path, "invalid path", error);
    char *partial = ray_alloc(n + 1);
    memcpy(partial, whole, n + 1);
    for (size_t i = 1; i <= n; i++) {
        if (partial[i] != '/' && partial[i]) continue;
        char kept = partial[i];
        partial[i] = 0;
        if (mkdir(partial, 0777) && errno != EEXIST) {
            ray_free(partial);
            return ray_file_error(path, strerror(errno), error);
        }
        partial[i] = kept;
    }
    ray_free(partial);
    return ray_files_isDirectory(path) ? 0 : ray_file_error(path, "not a directory", error);
}

/* 53 random bits: every value a double between 0 and 1 can hold evenly. */
Val ray_random_float(void) {
    uint64_t r;
    if (!ray_random_faked(&r) && getrandom(&r, sizeof r, 0) != sizeof r)
        ray_panic("no randomness available", "");
    double d = (double)(r >> 11) * (1.0 / 9007199254740992.0);
    Val bits;
    memcpy(&bits, &d, 8);
    return bits;
}
