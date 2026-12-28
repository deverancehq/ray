/* An HTTP/1.1 server, with or without TLS: one thread per connection, which
 * it keeps for the requests that follow. Everything read from the socket is
 * untrusted and bounded, and a panic in the handler costs one request. */
#include <errno.h>
#include <netdb.h>
#include <poll.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include "http.h"

#define HEAD_LIMIT (64u << 10)
#define REQUEST_LIMIT (10u << 20)
/* shortcut: a thread per connection; an event loop if thousands must stay open. */
#define CONNECTIONS 512
#define REQUESTS_PER_CONNECTION 100

typedef Val (*Handler)(Val closure, Val request);

typedef struct {
    sem_t slots;
    Val handler;
    void *tls; /* the context of the certificate, or null for plain HTTP */
    bool stopping;
    int64_t timeout; /* seconds to send a request */
} Server;

typedef struct {
    int socket;
    void *tls;
    Server *server;
} Connection;

/* The layout of `http.Reply`, to release what a handler returns. */
static const RoseField reply_fields[] = {
    { "status", &rose_type_integer }, { "headers", &rose_type_headers }, { "body", &rose_type_text },
};
static const RoseVariant reply_variant[] = { { "Reply", 3, reply_fields } };
static const RoseType reply_type = { K_RECORD, "Reply", 0, 0, 1, reply_variant };

static ssize_t receive(const Connection *c, char *to, size_t n) {
    return c->tls ? rose_tls_read(c->tls, to, (int)n) : recv(c->socket, to, n, 0);
}

static bool send_all(const Connection *c, const char *data, size_t n) {
    while (n) {
        ssize_t sent = c->tls ? rose_tls_write(c->tls, data, (int)(n < 1 << 20 ? n : 1 << 20))
                              : send(c->socket, data, n, MSG_NOSIGNAL);
        if (sent <= 0) return false;
        data += sent;
        n -= (size_t)sent;
    }
    return true;
}

static const char *reason(int status) {
    static const struct { int status; const char *reason; } known[] = {
        { 200, "OK" }, { 201, "Created" }, { 202, "Accepted" }, { 204, "No Content" }, { 301, "Moved Permanently" },
        { 302, "Found" }, { 303, "See Other" }, { 304, "Not Modified" }, { 307, "Temporary Redirect" },
        { 308, "Permanent Redirect" }, { 400, "Bad Request" }, { 401, "Unauthorized" }, { 403, "Forbidden" },
        { 404, "Not Found" }, { 405, "Method Not Allowed" }, { 409, "Conflict" }, { 413, "Content Too Large" },
        { 415, "Unsupported Media Type" }, { 422, "Unprocessable Content" }, { 429, "Too Many Requests" },
        { 431, "Request Header Fields Too Large" }, { 500, "Internal Server Error" }, { 501, "Not Implemented" },
        { 502, "Bad Gateway" }, { 503, "Service Unavailable" }, { 504, "Gateway Timeout" },
    };
    for (size_t i = 0; i < sizeof known / sizeof *known; i++)
        if (known[i].status == status) return known[i].reason;
    return "";
}

static void respond_status(const Connection *c, int status) {
    char out[160];
    int n = snprintf(out, sizeof out, "HTTP/1.1 %d %s\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", status,
                     reason(status));
    send_all(c, out, (size_t)n);
}

/* Appends more input; false on end, error or when the deadline passes. */
static bool more(const Connection *c, Buffer *input, time_t deadline) {
    char chunk[16384];
    if (time(0) > deadline) return false;
    ssize_t n = receive(c, chunk, sizeof chunk);
    if (n <= 0) return false;
    rose_buffer_add(input, chunk, (size_t)n);
    return true;
}

static bool mentions(const char *value, size_t n, const char *token) {
    size_t length = strlen(token);
    for (size_t i = 0; i + length <= n; i++)
        if (!strncasecmp(value + i, token, length)) return true;
    return false;
}

/* Builds the HttpRequest record from the start of `input`, which keeps what
 * follows it. Returns 0, the status that rejects the request, or -1 when the
 * client has nothing more to ask. */
static int read_request(const Connection *c, Buffer *pending, Val *out, bool *keep) {
    Buffer input = *pending;
    *pending = (Buffer){0};
    time_t deadline = time(0) + c->server->timeout;
    char *head_end = 0;
    int status = 400;
    Val headers = rose_map_new(&rose_type_text);
    while (!(head_end = input.data ? memmem(input.data, input.len, "\r\n\r\n", 4) : 0)) {
        if (input.len > HEAD_LIMIT) { status = 431; goto rejected; }
        if (!more(c, &input, deadline)) {
            if (!input.len) status = -1;
            goto rejected;
        }
    }
    size_t head = (size_t)(head_end - input.data) + 4;
    if (head > HEAD_LIMIT) { status = 431; goto rejected; }

    char *line_end = memmem(input.data, head, "\r\n", 2);
    char *first_space = memchr(input.data, ' ', (size_t)(line_end - input.data));
    if (!first_space) goto rejected;
    char *target = first_space + 1;
    char *second_space = memchr(target, ' ', (size_t)(line_end - target));
    if (!second_space || first_space == input.data || *target != '/' || strncmp(second_space + 1, "HTTP/1.", 7))
        goto rejected;
    *keep = second_space[8] != '0'; /* HTTP/1.0 closes unless asked */

    size_t content = 0;
    bool has_length = false;
    for (char *line = line_end + 2; line < head_end;) {
        char *end = memmem(line, (size_t)(input.data + head - line), "\r\n", 2);
        size_t n = (size_t)(end - line);
        /* Ambiguous framing is how requests get smuggled: reject it. */
        if (!strncasecmp(line, "content-length:", 15)) {
            if (has_length) goto rejected;
            has_length = true;
            char *digits = line + 15;
            while (*digits == ' ') digits++;
            if (digits >= end) goto rejected;
            for (; digits < end; digits++) {
                if (*digits < '0' || *digits > '9') goto rejected;
                content = content * 10 + (size_t)(*digits - '0');
                if (content > REQUEST_LIMIT) { status = 413; goto rejected; }
            }
        }
        if (!strncasecmp(line, "transfer-encoding:", 18)) { status = 501; goto rejected; }
        if (!strncasecmp(line, "connection:", 11)) {
            if (mentions(line + 11, n - 11, "close")) *keep = false;
            else if (mentions(line + 11, n - 11, "keep-alive")) *keep = true;
        }
        if (!rose_header_add(headers, line, n)) goto rejected;
        line = end + 2;
    }
    while (input.len < head + content)
        if (!more(c, &input, deadline)) goto rejected;

    /* `more` may have moved the buffer: work with offsets from here. */
    size_t method_length = (size_t)((const char *)memchr(input.data, ' ', input.len) - input.data);
    const char *path = input.data + method_length + 1;
    const char *path_end = memchr(path, ' ', input.len - method_length - 1);
    const char *query = memchr(path, '?', (size_t)(path_end - path));
    Val request = rose_record(5);
    Val *f = PTR(Record, request)->fields;
    f[0] = rose_text(input.data, (int64_t)method_length);
    f[1] = rose_text(path, (query ? query : path_end) - path);
    f[2] = query ? rose_text(query + 1, path_end - query - 1) : rose_text("", 0);
    f[3] = headers;
    f[4] = rose_text(input.data + head, (int64_t)content);
    if (input.len > head + content) rose_buffer_add(pending, input.data + head + content, input.len - head - content);
    rose_free(input.data);
    *out = request;
    return 0;

rejected:
    rose_free(input.data);
    rose_release(headers, &rose_type_headers);
    return status;
}

static bool send_reply(const Connection *c, Val reply, bool keep, bool head_only) {
    Val *f = PTR(Record, reply)->fields;
    int64_t status = f[0] >= 100 && f[0] <= 599 ? f[0] : 500;
    const Map *headers = PTR(Map, f[1]);
    const Text *body = PTR(Text, f[2]);
    Buffer out = {0};
    char line[96];
    snprintf(line, sizeof line, "HTTP/1.1 %d %s\r\n", (int)status, reason((int)status));
    rose_buffer_str(&out, line);
    for (int64_t i = 0; i < headers->used; i++) {
        if (!rose_entry(headers, i)) continue;
        const Text *name = PTR(Text, headers->keys[i]), *value = PTR(Text, headers->values[i]);
        /* Framing is ours; anything that could split the response is dropped. */
        if (!rose_header_valid(name, value) || !strcasecmp(name->data, "content-length") ||
            !strcasecmp(name->data, "connection") || !strcasecmp(name->data, "transfer-encoding"))
            continue;
        rose_buffer_add(&out, name->data, (size_t)name->len);
        rose_buffer_str(&out, ": ");
        rose_buffer_add(&out, value->data, (size_t)value->len);
        rose_buffer_str(&out, "\r\n");
    }
    snprintf(line, sizeof line, "Content-Length: %lld\r\nConnection: %s\r\n\r\n", (long long)body->len,
             keep ? "keep-alive" : "close");
    rose_buffer_str(&out, line);
    if (!head_only) rose_buffer_add(&out, body->data, (size_t)body->len);
    bool sent = send_all(c, out.data, out.len);
    rose_free(out.data);
    return sent;
}

/* The handler's reply, or 0 if it panicked. */
static Val answer(Server *server, Val request) {
    jmp_buf back;
    jmp_buf *outer = rose_recovery;
    if (setjmp(back)) {
        /* shortcut: what the request had allocated is lost with it. */
        rose_recovery = outer;
        return 0;
    }
    rose_recovery = &back;
    Handler code = (Handler)(intptr_t)PTR(Record, server->handler)->fields[0];
    Val reply = code(server->handler, request); /* takes the request */
    rose_recovery = outer;
    return reply;
}

static void *serve(void *argument) {
    Connection *c = argument;
    Server *server = c->server;
    rose_guard_stack();
    if (server->tls) c->tls = rose_tls_accept(server->tls, c->socket);
    Buffer input = {0};
    for (int served = 0; (!server->tls || c->tls) && served < REQUESTS_PER_CONNECTION; served++) {
        Val request;
        bool keep = false;
        int status = read_request(c, &input, &request, &keep);
        if (status) {
            if (status > 0) respond_status(c, status);
            break;
        }
        rose_websocket_forget();
        const Text *method = PTR(Text, PTR(Record, request)->fields[0]);
        bool head_only = !strcmp(method->data, "HEAD");
        Val reply = answer(server, request);
        if (!reply) {
            respond_status(c, 500);
            break;
        }
        if (rose_websocket_pending() && PTR(Record, reply)->fields[0] == 101) {
            rose_release(reply, &reply_type);
            /* The connection is the socket's from here on. */
            rose_websocket_run(c->socket, c->tls, input.data, input.len);
            rose_free(input.data);
            sem_post(&server->slots);
            free(c);
            __atomic_sub_fetch(&rose_running, 1, __ATOMIC_SEQ_CST);
            return 0;
        }
        rose_websocket_forget();
        keep = keep && served + 1 < REQUESTS_PER_CONNECTION && !__atomic_load_n(&server->stopping, __ATOMIC_RELAXED);
        bool sent = send_reply(c, reply, keep, head_only);
        rose_release(reply, &reply_type);
        if (!sent || !keep) break;
    }
    rose_free(input.data);
    if (c->tls) rose_tls_close(c->tls);
    /* Read what the client still has to say, so it gets the answer. */
    shutdown(c->socket, SHUT_WR);
    char rest[4096];
    for (int i = 0; i < 16 && recv(c->socket, rest, sizeof rest, 0) > 0; i++) {}
    close(c->socket);
    sem_post(&server->slots);
    free(c);
    __atomic_sub_fetch(&rose_running, 1, __ATOMIC_SEQ_CST);
    return 0;
}

/* Only returns when it cannot listen or the task is cancelled. */
static Val listen_on(Val address, int64_t port, void *tls, Val handler, int64_t timeout, Val *error) {
    if (timeout < 1 || timeout > 3600000) return rose_status_error("the timeout must be between 1 and 3600000", error);
    if (port < 1 || port > 65535) return rose_status_error("the port must be between 1 and 65535", error);
    char service[16];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM, .ai_flags = AI_PASSIVE }, *found;
    int code = getaddrinfo(PTR(Text, address)->data, service, &hints, &found);
    if (code) return rose_status_error(gai_strerror(code), error);
    int listener = socket(found->ai_family, found->ai_socktype | SOCK_CLOEXEC, found->ai_protocol);
    int yes = 1;
    if (listener >= 0) setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
    if (listener < 0 || bind(listener, found->ai_addr, found->ai_addrlen) || listen(listener, 128)) {
        const char *message = strerror(errno);
        freeaddrinfo(found);
        if (listener >= 0) close(listener);
        return rose_status_error(message, error);
    }
    freeaddrinfo(found);

    rose_start_threads();
    Server server = { .handler = handler, .tls = tls, .timeout = (timeout + 999) / 1000 };
    sem_init(&server.slots, 0, CONNECTIONS);
    signal(SIGPIPE, SIG_IGN);
    fflush(stdout);
    while (!rose_cancelled()) {
        struct pollfd ready = { listener, POLLIN, 0 };
        if (poll(&ready, 1, 200) <= 0) continue;
        int socket = accept4(listener, 0, 0, SOCK_CLOEXEC);
        if (socket < 0) continue;
        struct timeval idle = { 10, 0 };
        setsockopt(socket, SOL_SOCKET, SO_RCVTIMEO, &idle, sizeof idle);
        setsockopt(socket, SOL_SOCKET, SO_SNDTIMEO, &idle, sizeof idle);
        bool free_slot = false;
        while (!free_slot && !rose_cancelled()) {
            struct timespec until;
            clock_gettime(CLOCK_REALTIME, &until);
            until.tv_sec++;
            free_slot = !sem_timedwait(&server.slots, &until);
        }
        if (!free_slot) {
            close(socket);
            break;
        }
        Connection *c = malloc(sizeof *c);
        if (!c) { close(socket); sem_post(&server.slots); continue; }
        *c = (Connection){ socket, 0, &server };
        pthread_t thread;
        __atomic_add_fetch(&rose_running, 1, __ATOMIC_SEQ_CST);
        if (pthread_create(&thread, 0, serve, c)) serve(c);
        else pthread_detach(thread);
    }
    close(listener);
    __atomic_store_n(&server.stopping, true, __ATOMIC_RELAXED);
    rose_websockets_stop();
    for (int i = 0; i < CONNECTIONS; i++) sem_wait(&server.slots); /* let requests finish */
    sem_destroy(&server.slots);
    return rose_status_error("cancelled: another task failed", error);
}

Val rose_http_serve(Val address, int64_t port, Val handler, int64_t timeout, Val *error) {
    return listen_on(address, port, 0, handler, timeout, error);
}

Val rose_http_serveSecure(Val address, int64_t port, Val certificate, Val key, Val handler, int64_t timeout,
                          Val *error) {
    const char *why = 0;
    void *tls = rose_tls_server(PTR(Text, certificate)->data, PTR(Text, key)->data, &why);
    if (!tls) return rose_status_error(why, error);
    return listen_on(address, port, tls, handler, timeout, error);
}
