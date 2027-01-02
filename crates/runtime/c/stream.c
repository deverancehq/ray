/* Files by parts, live processes and the raw terminal. Linux only.
 *
 * Opening is what the permissions guard; what is open can be used by whoever
 * holds it, as a `network.Connection`. Whatever ends the program goes through
 * `ray_leave_system`: the terminal is restored and no child is left running. */
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
#include "ray.h"

#define CANCELLED "cancelled: another task failed"
#define CLOSED_FILE "the file is closed"
#define CLOSED_CHILD "the process is closed"
#define CHUNK 65536
#define READ_LIMIT ((int64_t)64 << 20)
#define UNREAD_LIMIT ((size_t)64 << 20)
#define TIMEOUT_LIMIT 3600000
#define CHILDREN_LIMIT 1024
#define SLICE 20

static int64_t clock_now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* -1 without a timeout. */
static int64_t deadline_of(Val timeout) {
    if (!timeout) return -1;
    int64_t milliseconds = PTR(Box, timeout)->value;
    if (milliseconds < 0 || milliseconds > TIMEOUT_LIMIT) ray_panic("the timeout must be between 0 and 3600000", "");
    return clock_now() + milliseconds;
}

static bool expired_at(int64_t deadline) { return deadline >= 0 && clock_now() >= deadline; }

static bool limit_valid(int64_t limit) { return limit >= 1 && limit <= READ_LIMIT; }
#define LIMIT_MESSAGE "`limit` must be between 1 and 67108864"

/* ---- what has to be undone when the program ends ---- */

static volatile pid_t children[CHILDREN_LIMIT]; /* 0 free, -1 reserved */
static volatile sig_atomic_t raw_active;
static struct termios cooked, uncooked;

/* Only async-signal-safe calls: it also runs from signal handlers. */
void ray_leave_system(void) {
    int kept = errno;
    if (raw_active) tcsetattr(0, TCSANOW, &cooked);
    for (int i = 0; i < CHILDREN_LIMIT; i++)
        if (children[i] > 0) kill(children[i], SIGKILL);
    errno = kept;
}

void ray_end_signal(int number) {
    ray_leave_system();
    signal(number, SIG_DFL);
    raise(number);
}

static void install(int number, void (*handler)(int), bool only_default) {
    struct sigaction current, action = { .sa_handler = handler, .sa_flags = SA_NODEFER | SA_RESTART | SA_ONSTACK };
    if (only_default && (sigaction(number, 0, &current) || current.sa_handler != SIG_DFL)) return;
    sigaction(number, &action, 0);
}

static void suspended(int number) {
    int kept = errno;
    if (raw_active) tcsetattr(0, TCSANOW, &cooked);
    signal(number, SIG_DFL);
    raise(number);
    install(number, suspended, false);
    errno = kept;
}

static void resumed(int number) {
    (void)number;
    int kept = errno;
    /* In the background, changing the terminal would stop the program again. */
    if (raw_active && tcgetpgrp(0) == getpgrp()) tcsetattr(0, TCSANOW, &uncooked);
    errno = kept;
}

static void watch(void) {
    static const int ending[] = { SIGINT, SIGTERM, SIGHUP, SIGQUIT, SIGPIPE, SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV };
    for (size_t i = 0; i < sizeof ending / sizeof *ending; i++) install(ending[i], ray_end_signal, true);
    atexit(ray_leave_system);
}

static pthread_once_t watching = PTHREAD_ONCE_INIT;

/* ---- files ---- */

typedef struct {
    Handle handle; /* `descriptor` is -1 once closed */
    pthread_mutex_t lock;
    Val path;
    char *buffer; /* read ahead by `readLine` */
    size_t start, end;
} File;

static void close_file(File *file) {
    pthread_mutex_lock(&file->lock);
    if (file->handle.descriptor >= 0) close((int)file->handle.descriptor);
    file->handle.descriptor = -1;
    ray_free(file->buffer);
    file->buffer = 0;
    file->start = file->end = 0;
    pthread_mutex_unlock(&file->lock);
}

static void release_file(Handle *handle) {
    File *file = (File *)handle;
    close_file(file);
    pthread_mutex_destroy(&file->lock);
    ray_release(file->path, &ray_type_text);
}

static Val open_file(Val path, int flags, Val *error) {
    if (ray_cancelled()) return ray_file_error(path, CANCELLED, error);
    char buffer[64];
    int held;
    const char *opened = ray_use_path(path, &held, buffer, sizeof buffer);
    /* Without blocking, so that a named pipe cannot hang the program here. */
    int fd = open(opened, flags | O_CLOEXEC | O_NOCTTY | O_NONBLOCK, 0666);
    int code = errno;
    if (held >= 0) close(held);
    if (fd < 0) return ray_file_error(path, strerror(code), error);
    struct stat info;
    if (fstat(fd, &info) || !(S_ISREG(info.st_mode) || S_ISCHR(info.st_mode))) {
        close(fd);
        return ray_file_error(path, "not a file", error);
    }
    File *file = ray_alloc(sizeof *file);
    *file = (File){ .handle = { 1, release_file, fd }, .path = path };
    pthread_mutex_init(&file->lock, 0);
    ray_retain(path);
    return VAL(file);
}

Val ray_files_open(Val path, Val *error) { return open_file(path, O_RDONLY, error); }
Val ray_files_create(Val path, Val *error) { return open_file(path, O_WRONLY | O_CREAT | O_TRUNC, error); }
Val ray_files_openAppend(Val path, Val *error) { return open_file(path, O_WRONLY | O_CREAT | O_APPEND, error); }
Val ray_files_openUpdate(Val path, Val *error) { return open_file(path, O_RDWR | O_CREAT, error); }

/* The descriptor with the lock held, or -1 with the lock released and `*error` set. */
static int use_file(File *file, Val *error) {
    const char *why = ray_cancelled() ? CANCELLED : 0;
    pthread_mutex_lock(&file->lock);
    if (!why && file->handle.descriptor < 0) why = CLOSED_FILE;
    if (!why) return (int)file->handle.descriptor;
    pthread_mutex_unlock(&file->lock);
    ray_file_error(file->path, why, error);
    return -1;
}

static Val leave_file(File *file, const char *why, Val *error) {
    pthread_mutex_unlock(&file->lock);
    return why ? ray_file_error(file->path, why, error) : 0;
}

Val ray_files_readChunk(Val handle, int64_t limit, Val *error) {
    File *file = PTR(File, handle);
    int fd = use_file(file, error);
    if (fd < 0) return 0;
    if (!limit_valid(limit)) return leave_file(file, LIMIT_MESSAGE, error);
    Val out = 0;
    size_t buffered = file->end - file->start;
    if (buffered) {
        size_t taken = buffered < (size_t)limit ? buffered : (size_t)limit;
        out = ray_box(ray_text(file->buffer + file->start, (int64_t)taken));
        file->start += taken;
    } else {
        char *chunk = ray_alloc((size_t)limit);
        ssize_t n;
        while ((n = read(fd, chunk, (size_t)limit)) < 0 && errno == EINTR) {}
        int code = errno;
        if (n > 0) out = ray_box(ray_text(chunk, n));
        ray_free(chunk);
        if (n < 0) return leave_file(file, strerror(code), error);
    }
    leave_file(file, 0, error);
    return out;
}

/* A line without its ending, as a value of type `Text?`. */
static Val line_value(Buffer *line, bool ended, const char **why) {
    if (ended && line->len && line->data[line->len - 1] == '\r') line->data[--line->len] = 0;
    if (line->len && !ray_utf8(line->data, (int64_t)line->len)) {
        *why = "the line is not UTF-8";
        ray_free(line->data);
        *line = (Buffer){0};
        return 0;
    }
    return ray_box(ray_buffer_text(line));
}

Val ray_files_readLine(Val handle, int64_t limit, Val *error) {
    File *file = PTR(File, handle);
    int fd = use_file(file, error);
    if (fd < 0) return 0;
    if (!limit_valid(limit)) return leave_file(file, LIMIT_MESSAGE, error);
    if (!file->buffer) file->buffer = ray_alloc(CHUNK);
    Buffer line = {0};
    bool ended = false, any = false;
    const char *why = 0;
    while (!ended && !why) {
        if (file->start == file->end) {
            ssize_t n = read(fd, file->buffer, CHUNK);
            if (n < 0 && errno == EINTR) continue;
            if (n < 0) why = strerror(errno);
            if (n <= 0) break;
            file->start = 0;
            file->end = (size_t)n;
        }
        char *from = file->buffer + file->start;
        char *newline = memchr(from, '\n', file->end - file->start);
        size_t length = newline ? (size_t)(newline - from) : file->end - file->start;
        ended = newline != 0;
        any = true;
        if (line.len + length > (size_t)limit) why = "the line is longer than `limit`";
        else if (length) ray_buffer_add(&line, from, length);
        file->start += length + (ended ? 1 : 0);
        if (ray_cancelled()) why = CANCELLED;
    }
    Val out = 0;
    if (!why && any) out = line_value(&line, ended, &why);
    ray_free(line.data);
    leave_file(file, why, error);
    return out;
}

/* Writing and seeking act where reading got to, not where it read ahead to. */
static bool settle(File *file, int fd) {
    off_t ahead = (off_t)(file->end - file->start);
    file->start = file->end = 0;
    return !ahead || lseek(fd, -ahead, SEEK_CUR) >= 0;
}

static Val put_parts(Val handle, const char *data, size_t length, Val *error) {
    File *file = PTR(File, handle);
    int fd = use_file(file, error);
    if (fd < 0) return 0;
    /* A device that cannot seek has nothing to go back over. */
    if (!settle(file, fd) && errno != ESPIPE) return leave_file(file, strerror(errno), error);
    while (length) {
        ssize_t n = write(fd, data, length);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return leave_file(file, strerror(errno), error);
        data += n;
        length -= (size_t)n;
        if (ray_cancelled()) return leave_file(file, CANCELLED, error);
    }
    return leave_file(file, 0, error);
}

Val ray_files_writeChunk(Val handle, Val data, Val *error) {
    return put_parts(handle, ray_data(PTR(Text, data)), (size_t)PTR(Text, data)->len, error);
}

Val ray_files_writeLine(Val handle, Val line, Val *error) {
    Buffer whole = {0};
    ray_buffer_add(&whole, PTR(Text, line)->data, (size_t)PTR(Text, line)->len);
    ray_buffer_add(&whole, "\n", 1);
    Val out = put_parts(handle, whole.data, whole.len, error);
    ray_free(whole.data);
    return out;
}

Val ray_files_seek(Val handle, int64_t position, Val *error) {
    File *file = PTR(File, handle);
    int fd = use_file(file, error);
    if (fd < 0) return 0;
    file->start = file->end = 0;
    const char *why = lseek(fd, (off_t)position, SEEK_SET) < 0 ? strerror(errno) : 0;
    return leave_file(file, why, error);
}

Val ray_files_position(Val handle, Val *error) {
    File *file = PTR(File, handle);
    int fd = use_file(file, error);
    if (fd < 0) return 0;
    off_t at = lseek(fd, 0, SEEK_CUR);
    if (at < 0) return leave_file(file, strerror(errno), error);
    at -= (off_t)(file->end - file->start);
    leave_file(file, 0, error);
    return at;
}

Val ray_files_size(Val handle, Val *error) {
    File *file = PTR(File, handle);
    int fd = use_file(file, error);
    if (fd < 0) return 0;
    struct stat info;
    if (fstat(fd, &info)) return leave_file(file, strerror(errno), error);
    leave_file(file, 0, error);
    return info.st_size;
}

Val ray_files_close(Val handle) {
    close_file(PTR(File, handle));
    return 0;
}

/* ---- processes ---- */

typedef struct {
    int fd; /* -1 at the end of the stream */
    Buffer data; /* read and not yet taken, from `taken` on */
    size_t taken, searched;
} Stream;

typedef struct {
    Handle handle; /* `descriptor` is the input of the program, -1 once closed */
    pthread_mutex_t lock; /* never held while waiting */
    pid_t pid;
    int slot; /* in `children`, -1 once reaped */
    int status;
    bool closed;
    Stream streams[2]; /* output, errors */
} Child;

static void reap(Child *child) {
    if (child->slot < 0) return;
    /* Forgotten first: afterwards its number may be another process. */
    children[child->slot] = 0;
    child->slot = -1;
    int status = 0;
    while (waitpid(child->pid, &status, 0) < 0 && errno == EINTR) {}
    child->status = WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
}

static void close_input(Child *child) {
    if (child->handle.descriptor >= 0) close((int)child->handle.descriptor);
    child->handle.descriptor = -1;
}

static void close_child(Child *child) {
    pthread_mutex_lock(&child->lock);
    if (!child->closed) {
        if (child->slot >= 0) kill(child->pid, SIGKILL);
        reap(child);
        close_input(child);
        for (int i = 0; i < 2; i++) {
            if (child->streams[i].fd >= 0) close(child->streams[i].fd);
            child->streams[i].fd = -1;
            ray_free(child->streams[i].data.data);
            child->streams[i].data = (Buffer){0};
        }
        child->closed = true;
    }
    pthread_mutex_unlock(&child->lock);
}

static void release_child(Handle *handle) {
    close_child((Child *)handle);
    pthread_mutex_destroy(&((Child *)handle)->lock);
}

Val ray_process_start(Val program, Val arguments, Val *error) {
    if (ray_cancelled()) return ray_error(CANCELLED, error);
    pthread_once(&watching, watch);
    int slot = 0;
    pid_t empty = 0;
    for (; slot < CHILDREN_LIMIT; slot++, empty = 0)
        if (__atomic_compare_exchange_n(&children[slot], &empty, -1, false, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) break;
    if (slot == CHILDREN_LIMIT) return ray_error("too many processes are running", error);
    int pipes[3][2] = { { -1, -1 }, { -1, -1 }, { -1, -1 } };
    const char *why = 0;
    for (int i = 0; i < 3 && !why; i++)
        if (pipe2(pipes[i], O_CLOEXEC)) why = strerror(errno);
    pid_t pid = -1;
    if (!why) why = ray_spawn(program, arguments, pipes[0][0], pipes[1][1], pipes[2][1], &pid);
    /* The ends that are the program's, and on failure ours too. */
    for (int i = 0; i < 3; i++) {
        int theirs = i == 0 ? 0 : 1;
        if (pipes[i][theirs] >= 0) close(pipes[i][theirs]);
        if (why && pipes[i][!theirs] >= 0) close(pipes[i][!theirs]);
    }
    if (why) {
        children[slot] = 0;
        return ray_error(why, error);
    }
    children[slot] = pid;
    Child *child = ray_alloc(sizeof *child);
    *child = (Child){ .handle = { 1, release_child, pipes[0][1] }, .pid = pid, .slot = slot };
    child->streams[0].fd = pipes[1][0];
    child->streams[1].fd = pipes[2][0];
    fcntl(pipes[0][1], F_SETFL, O_NONBLOCK);
    fcntl(pipes[1][0], F_SETFL, O_NONBLOCK);
    fcntl(pipes[2][0], F_SETFL, O_NONBLOCK);
    pthread_mutex_init(&child->lock, 0);
    return VAL(child);
}

static bool full(const Stream *stream) { return stream->data.len - stream->taken >= UNREAD_LIMIT; }

/* Takes what the program has written, on both streams, so that it never waits
 * for one of them to be read while it is asked for the other. */
static void pump(Child *child) {
    for (int i = 0; i < 2; i++) {
        Stream *stream = &child->streams[i];
        if (stream->taken && stream->taken >= stream->data.len / 2) {
            stream->data.len -= stream->taken;
            memmove(stream->data.data, stream->data.data + stream->taken, stream->data.len);
            stream->searched -= stream->taken;
            stream->taken = 0;
        }
        char chunk[CHUNK];
        for (int turns = 0; turns < 16 && stream->fd >= 0 && !full(stream); turns++) {
            ssize_t n = read(stream->fd, chunk, sizeof chunk);
            if (n > 0) ray_buffer_add(&stream->data, chunk, (size_t)n);
            else if (n < 0 && errno == EINTR) continue;
            else {
                if (n == 0 || errno != EAGAIN) {
                    close(stream->fd);
                    stream->fd = -1;
                }
                break;
            }
        }
    }
}

/* Waits a moment for something to happen; the lock is not held. */
static void rest(int input, int output, int errors) {
    struct pollfd fds[3] = { { input, POLLOUT, 0 }, { output, POLLIN, 0 }, { errors, POLLIN, 0 } };
    poll(fds, 3, SLICE);
}

static Val child_read(Val handle, int which, bool by_line, int64_t limit, Val timeout, Val *error) {
    Child *child = PTR(Child, handle);
    if (!limit_valid(limit)) return ray_error(LIMIT_MESSAGE, error);
    int64_t deadline = deadline_of(timeout);
    fflush(stdout); /* what was written must show before the wait */
    for (;;) {
        if (ray_cancelled()) return ray_error(CANCELLED, error);
        pthread_mutex_lock(&child->lock);
        const char *why = child->closed ? CLOSED_CHILD : 0;
        Val out = 0;
        bool done = why != 0;
        if (!done) {
            pump(child);
            Stream *stream = &child->streams[which];
            /* Nothing was read yet: no buffer to point into. */
            char *from = stream->data.data ? stream->data.data + stream->taken : "";
            size_t ready = stream->data.len - stream->taken;
            if (!by_line) {
                if (ready) {
                    size_t taken = ready < (size_t)limit ? ready : (size_t)limit;
                    out = ray_box(ray_text(from, (int64_t)taken));
                    stream->taken += taken;
                    stream->searched = stream->taken;
                    done = true;
                } else done = stream->fd < 0;
            } else {
                if (stream->searched < stream->taken) stream->searched = stream->taken;
                size_t unsearched = stream->data.len - stream->searched;
                char *newline = unsearched ? memchr(stream->data.data + stream->searched, '\n', unsearched) : 0;
                size_t length = newline ? (size_t)(newline - from) : ready;
                /* What has no newline need not be searched again; a newline left
                 * for later must be found again. */
                stream->searched = newline ? (size_t)(newline - stream->data.data) : stream->data.len;
                if (length > (size_t)limit) {
                    why = "the line is longer than `limit`";
                    done = true;
                } else if (newline || (stream->fd < 0 && ready)) {
                    Buffer line = {0};
                    ray_buffer_add(&line, from, length);
                    stream->taken += length + (newline ? 1 : 0);
                    stream->searched = stream->taken;
                    out = line_value(&line, newline != 0, &why);
                    done = true;
                } else done = stream->fd < 0;
            }
            if (!done && full(&child->streams[!which])) {
                why = "more than 64 MiB of the other stream is unread";
                done = true;
            }
        }
        int output = child->streams[0].fd, errors = child->streams[1].fd;
        pthread_mutex_unlock(&child->lock);
        if (done) return why ? ray_error(why, error) : out;
        if (expired_at(deadline)) return ray_error("timed out", error);
        rest(-1, output, errors);
    }
}

Val ray_process_readChunk(Val child, int64_t limit, Val timeout, Val *error) {
    return child_read(child, 0, false, limit, timeout, error);
}
Val ray_process_readErrorChunk(Val child, int64_t limit, Val timeout, Val *error) {
    return child_read(child, 1, false, limit, timeout, error);
}
Val ray_process_readLine(Val child, int64_t limit, Val timeout, Val *error) {
    return child_read(child, 0, true, limit, timeout, error);
}
Val ray_process_readErrorLine(Val child, int64_t limit, Val timeout, Val *error) {
    return child_read(child, 1, true, limit, timeout, error);
}

/* A write to a program that no longer reads fails instead of ending this one. */
static ssize_t write_to_pipe(int fd, const char *data, size_t length) {
    sigset_t pipe_signal, before;
    sigemptyset(&pipe_signal);
    sigaddset(&pipe_signal, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &pipe_signal, &before);
    ssize_t n = write(fd, data, length);
    int code = errno;
    if (n < 0 && code == EPIPE) {
        struct timespec none = { 0, 0 };
        sigtimedwait(&pipe_signal, 0, &none);
    }
    pthread_sigmask(SIG_SETMASK, &before, 0);
    errno = code;
    return n;
}

static Val child_write(Val handle, const char *data, size_t length, Val *error) {
    Child *child = PTR(Child, handle);
    for (;;) {
        if (ray_cancelled()) return ray_error(CANCELLED, error);
        pthread_mutex_lock(&child->lock);
        const char *why = child->closed ? CLOSED_CHILD : child->handle.descriptor < 0 ? "the input is closed" : 0;
        if (!why) {
            pump(child);
            ssize_t n = length ? write_to_pipe((int)child->handle.descriptor, data, length) : 0;
            if (n >= 0) {
                data += n;
                length -= (size_t)n;
            } else if (errno != EAGAIN && errno != EINTR) {
                why = errno == EPIPE ? "the program closed its input" : strerror(errno);
            } else if (full(&child->streams[0]) || full(&child->streams[1])) {
                why = "more than 64 MiB of output is unread";
            }
        }
        int input = (int)child->handle.descriptor, output = child->streams[0].fd, errors = child->streams[1].fd;
        pthread_mutex_unlock(&child->lock);
        if (why) return ray_error(why, error);
        if (!length) return 0;
        rest(input, output, errors);
    }
}

Val ray_process_writeChunk(Val child, Val data, Val *error) {
    return child_write(child, ray_data(PTR(Text, data)), (size_t)PTR(Text, data)->len, error);
}

Val ray_process_writeLine(Val child, Val line, Val *error) {
    Buffer whole = {0};
    ray_buffer_add(&whole, PTR(Text, line)->data, (size_t)PTR(Text, line)->len);
    ray_buffer_add(&whole, "\n", 1);
    Val out = child_write(child, whole.data, whole.len, error);
    ray_free(whole.data);
    return out;
}

Val ray_process_closeInput(Val handle) {
    Child *child = PTR(Child, handle);
    pthread_mutex_lock(&child->lock);
    close_input(child);
    pthread_mutex_unlock(&child->lock);
    return 0;
}

/* `Integer?`: none while it is still running after `timeout`. */
Val ray_process_wait(Val handle, Val timeout, Val *error) {
    Child *child = PTR(Child, handle);
    int64_t deadline = deadline_of(timeout);
    fflush(stdout);
    for (;;) {
        if (ray_cancelled()) return ray_error(CANCELLED, error);
        pthread_mutex_lock(&child->lock);
        const char *why = 0;
        if (child->slot >= 0) {
            pump(child);
            siginfo_t info = { 0 };
            if (!waitid(P_PID, (id_t)child->pid, &info, WEXITED | WNOHANG | WNOWAIT) && info.si_pid) {
                reap(child);
                pump(child);
            } else if (full(&child->streams[0]) || full(&child->streams[1])) {
                why = "more than 64 MiB of output is unread";
            }
        }
        bool done = child->slot < 0;
        int status = child->status;
        int output = child->streams[0].fd, errors = child->streams[1].fd;
        pthread_mutex_unlock(&child->lock);
        if (done) return ray_box(status);
        if (why) return ray_error(why, error);
        if (expired_at(deadline)) return 0;
        rest(-1, output, errors);
    }
}

static void signal_child(Val handle, int number) {
    Child *child = PTR(Child, handle);
    pthread_mutex_lock(&child->lock);
    if (child->slot >= 0) kill(child->pid, number);
    pthread_mutex_unlock(&child->lock);
}

Val ray_process_terminate(Val child) {
    signal_child(child, SIGTERM);
    return 0;
}

Val ray_process_kill(Val child) {
    signal_child(child, SIGKILL);
    return 0;
}

Val ray_process_close(Val child) {
    close_child(PTR(Child, child));
    return 0;
}

/* ---- terminal ---- */

/* The variants of `terminal.Key`, in the order it declares them. */
enum {
    KEY_CHARACTER, KEY_ENTER, KEY_ESCAPE, KEY_BACKSPACE, KEY_TAB, KEY_UP, KEY_DOWN, KEY_LEFT, KEY_RIGHT,
    KEY_HOME, KEY_END, KEY_PAGE_UP, KEY_PAGE_DOWN, KEY_DELETE, KEY_CONTROL, KEY_UNKNOWN
};

typedef struct {
    Handle handle; /* `descriptor` is -1 once restored */
} RawMode;

static pthread_mutex_t terminal_lock = PTHREAD_MUTEX_INITIALIZER;

static void restore(RawMode *mode) {
    pthread_mutex_lock(&terminal_lock);
    if (mode->handle.descriptor >= 0) {
        tcsetattr(0, TCSANOW, &cooked);
        raw_active = 0;
        mode->handle.descriptor = -1;
    }
    pthread_mutex_unlock(&terminal_lock);
}

static void release_raw(Handle *handle) { restore((RawMode *)handle); }

Val ray_terminal_raw(Val *error) {
    pthread_once(&watching, watch);
    pthread_mutex_lock(&terminal_lock);
    const char *why = 0;
    if (raw_active) why = "the terminal is already in raw mode";
    else if (!isatty(0) || tcgetattr(0, &cooked)) why = "standard input is not a terminal";
    else {
        uncooked = cooked;
        /* Signal keys keep working, so that a stuck program can be stopped. */
        uncooked.c_lflag &= ~(tcflag_t)(ICANON | ECHO | IEXTEN);
        uncooked.c_iflag &= ~(tcflag_t)(IXON | ICRNL | INLCR | ISTRIP);
        uncooked.c_cc[VMIN] = 1;
        uncooked.c_cc[VTIME] = 0;
        install(SIGTSTP, suspended, true);
        install(SIGCONT, resumed, true);
        raw_active = 1; /* before the change, so that a signal undoes it */
        if (tcsetattr(0, TCSANOW, &uncooked)) {
            why = strerror(errno);
            raw_active = 0;
        }
    }
    pthread_mutex_unlock(&terminal_lock);
    if (why) return ray_error(why, error);
    RawMode *mode = ray_alloc(sizeof *mode);
    mode->handle = (Handle){ 1, release_raw, 0 };
    return VAL(mode);
}

Val ray_terminal_close(Val mode) {
    restore(PTR(RawMode, mode));
    return 0;
}

Val ray_terminal_size(Val *error) {
    struct winsize size;
    for (int fd = 1; fd >= 0; fd--) {
        if (ioctl(fd, TIOCGWINSZ, &size) || !size.ws_col || !size.ws_row) continue;
        Val out = ray_record(2);
        PTR(Record, out)->fields[0] = size.ws_col;
        PTR(Record, out)->fields[1] = size.ws_row;
        return out;
    }
    return ray_error("there is no terminal, or its size is unknown", error);
}

/* The next byte, or -1 when none arrives in `milliseconds`. */
static int following_byte(int milliseconds) {
    struct pollfd fd = { 0, POLLIN, 0 };
    unsigned char byte;
    if (poll(&fd, 1, milliseconds) <= 0 || read(0, &byte, 1) != 1) return -1;
    return byte;
}

static Val key(int tag, Val field, bool has_field) {
    Val out = ray_record(has_field ? 2 : 1);
    PTR(Record, out)->fields[0] = tag;
    if (has_field) PTR(Record, out)->fields[1] = field;
    return out;
}

static int escape_key(const char *sequence) {
    static const struct { const char *sequence; int tag; } known[] = {
        { "[A", KEY_UP }, { "[B", KEY_DOWN }, { "[C", KEY_RIGHT }, { "[D", KEY_LEFT },
        { "OA", KEY_UP }, { "OB", KEY_DOWN }, { "OC", KEY_RIGHT }, { "OD", KEY_LEFT },
        { "[H", KEY_HOME }, { "OH", KEY_HOME }, { "[1~", KEY_HOME }, { "[7~", KEY_HOME },
        { "[F", KEY_END }, { "OF", KEY_END }, { "[4~", KEY_END }, { "[8~", KEY_END },
        { "[3~", KEY_DELETE }, { "[5~", KEY_PAGE_UP }, { "[6~", KEY_PAGE_DOWN },
    };
    for (size_t i = 0; i < sizeof known / sizeof *known; i++)
        if (!strcmp(sequence, known[i].sequence)) return known[i].tag;
    return KEY_UNKNOWN;
}

/* A `Text` has to be UTF-8, whatever the terminal sent. */
static Val unknown_key(const char *bytes, size_t length) {
    bool readable = ray_utf8(bytes, (int64_t)length);
    return key(KEY_UNKNOWN, readable ? ray_text(bytes, (int64_t)length) : ray_cstring("\xef\xbf\xbd"), true);
}

static Val decode_key(unsigned char first) {
    char bytes[32] = { (char)first };
    size_t length = 1;
    if (first == 27) {
        int next = following_byte(50);
        if (next < 0) return key(KEY_ESCAPE, 0, false);
        bytes[length++] = (char)next;
        /* The rest of a character typed with Alt. */
        for (int more = next >= 0xc0 ? (next >= 0xf0 ? 3 : next >= 0xe0 ? 2 : 1) : 0; more; more--) {
            int part = following_byte(50);
            if (part >= 0) bytes[length++] = (char)part;
        }
        /* `ESC [` or `ESC O`, parameters, and a byte from `@` to `~`. */
        while ((next == '[' || next == 'O') && length < sizeof bytes - 1) {
            int part = following_byte(50);
            if (part < 0) break;
            bytes[length++] = (char)part;
            if (part >= 0x40 && part <= 0x7e) break;
        }
        int tag = escape_key(bytes + 1);
        if (tag != KEY_UNKNOWN) return key(tag, 0, false);
        return unknown_key(bytes, length);
    }
    if (first == '\r' || first == '\n') return key(KEY_ENTER, 0, false);
    if (first == '\t') return key(KEY_TAB, 0, false);
    if (first == 127 || first == 8) return key(KEY_BACKSPACE, 0, false);
    if (first >= 1 && first <= 26) {
        char letter = (char)('a' + first - 1);
        return key(KEY_CONTROL, ray_text(&letter, 1), true);
    }
    size_t whole = first >= 0xf0 ? 4 : first >= 0xe0 ? 3 : first >= 0xc0 ? 2 : 1;
    while (length < whole) {
        int part = following_byte(50);
        if (part < 0) break;
        bytes[length++] = (char)part;
    }
    bool shown = first >= 32 && ray_utf8(bytes, (int64_t)length);
    return shown ? key(KEY_CHARACTER, ray_text(bytes, (int64_t)length), true) : unknown_key(bytes, length);
}

/* `Key?`: none when no key arrives within `timeout`. */
Val ray_terminal_readKey(Val mode, Val timeout, Val *error) {
    int64_t deadline = deadline_of(timeout);
    fflush(stdout);
    for (;;) {
        if (ray_cancelled()) return ray_error(CANCELLED, error);
        if (PTR(RawMode, mode)->handle.descriptor < 0) return ray_error("raw mode is closed", error);
        struct pollfd fd = { 0, POLLIN, 0 };
        if (poll(&fd, 1, expired_at(deadline) ? 0 : SLICE) > 0) {
            unsigned char first;
            ssize_t n = read(0, &first, 1);
            if (n == 1) return ray_box(decode_key(first));
            if (n == 0 || (errno != EINTR && errno != EAGAIN)) return ray_error("the terminal is gone", error);
        } else if (expired_at(deadline)) {
            return 0;
        }
    }
}
