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
#define BODY_MAXIMUM ((int64_t)1 << 40)
#define CHUNK_LINE 1024
/* shortcut: a thread per connection; an event loop if thousands must stay open. */
#define CONNECTIONS 512
#define REQUESTS_PER_CONNECTION 100
/* How long requests in flight may take once the process is asked to stop. */
#define GRACE_SECONDS 10

typedef Val (*Handler)(Val closure, Val request);

typedef struct {
    sem_t slots;
    Val handler;
    void *tls; /* the context of the certificate, or null for plain HTTP */
    bool stopping;
    int64_t timeout; /* seconds to send a request */
    int64_t limit;   /* of a request body */
    bool streaming;  /* the handler receives the body itself */
} Server;

/* What is left of the body of a request. */
typedef struct {
    bool chunked, done, failed;
    bool awaited; /* the client waits for `100 Continue` */
    bool after;   /* a chunk was read: its line end comes first */
    size_t left;  /* of the body, or of the chunk */
    size_t total; /* of the chunks announced */
} Body;

typedef struct Writer Writer;

typedef struct {
    int socket;
    void *tls;
    Server *server;
    Buffer input; /* read and not used yet */
    Body body;
    bool modern; /* HTTP/1.1 */
    Writer *writer;
} Connection;

/* The connection whose handler runs on this thread, for `receivePart`. */
static _Thread_local Connection *current;

/* SIGINT and SIGTERM stop every server while one is listening, and keep their
 * usual effect otherwise. A second one ends the process at once. */
static const int stop_signals[] = { SIGINT, SIGTERM };
static struct sigaction before[2];
static int asked_to_stop;
static int listening;
static pthread_mutex_t listening_lock = PTHREAD_MUTEX_INITIALIZER;

static void ask_to_stop(int number) {
    if (!__atomic_exchange_n(&asked_to_stop, 1, __ATOMIC_SEQ_CST)) return;
    ray_leave_system();
    signal(number, SIG_DFL);
    raise(number);
}

static bool stop_asked(void) { return __atomic_load_n(&asked_to_stop, __ATOMIC_SEQ_CST); }

static void watch_signals(void) {
    struct sigaction stop = { .sa_handler = ask_to_stop, .sa_flags = SA_RESTART };
    pthread_mutex_lock(&listening_lock);
    for (int i = 0; !listening && i < 2; i++) {
        sigaction(stop_signals[i], 0, &before[i]);
        /* One that is ignored, as under `nohup`, stays ignored. */
        if (before[i].sa_handler == SIG_DFL || before[i].sa_handler == ray_end_signal) sigaction(stop_signals[i], &stop, 0);
    }
    listening++;
    pthread_mutex_unlock(&listening_lock);
}

static void unwatch_signals(void) {
    pthread_mutex_lock(&listening_lock);
    if (!--listening) {
        for (int i = 0; i < 2; i++) sigaction(stop_signals[i], &before[i], 0);
        __atomic_store_n(&asked_to_stop, 0, __ATOMIC_SEQ_CST);
    }
    pthread_mutex_unlock(&listening_lock);
}

/* Waits for the next request of a connection; false when the server stops
 * first, or the client stays silent as long as a read would wait. */
static bool next_request(const Connection *c) {
    struct pollfd ready = { c->socket, POLLIN, 0 };
    for (int waited = 0; waited < 50; waited++) {
        if (c->tls && ray_tls_pending(c->tls)) return true;
        if (poll(&ready, 1, 200) > 0) return true;
        if (__atomic_load_n(&c->server->stopping, __ATOMIC_RELAXED)) return false;
    }
    return false;
}

/* The layout of `http.Reply`, to release what a handler returns. */
static const RayField reply_fields[] = {
    { "status", &ray_type_integer }, { "headers", &ray_type_headers }, { "body", &ray_type_text },
};
static const RayVariant reply_variant[] = { { "Reply", 3, reply_fields } };
static const RayType reply_type = { K_RECORD, "Reply", 0, 0, 1, reply_variant };

static ssize_t receive(const Connection *c, char *to, size_t n) {
    return c->tls ? ray_tls_read(c->tls, to, (int)n) : recv(c->socket, to, n, 0);
}

static bool send_all(const Connection *c, const char *data, size_t n) {
    while (n) {
        ssize_t sent = c->tls ? ray_tls_write(c->tls, data, (int)(n < 1 << 20 ? n : 1 << 20))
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
static bool more(Connection *c, time_t deadline) {
    char chunk[16384];
    if (time(0) > deadline) return false;
    ssize_t n = receive(c, chunk, sizeof chunk);
    if (n <= 0) return false;
    ray_buffer_add(&c->input, chunk, (size_t)n);
    return true;
}

static void consume(Buffer *b, size_t n) {
    b->len -= n;
    if (b->len) memmove(b->data, b->data + n, b->len);
}

static bool mentions(const char *value, size_t n, const char *token) {
    size_t length = strlen(token);
    for (size_t i = 0; i + length <= n; i++)
        if (!strncasecmp(value + i, token, length)) return true;
    return false;
}

/* Tells a client that waits for it to send the body. */
static bool proceed(Connection *c) {
    static const char go_on[] = "HTTP/1.1 100 Continue\r\n\r\n";
    if (!c->body.awaited) return true;
    c->body.awaited = false;
    return send_all(c, go_on, sizeof go_on - 1);
}

/* The length of the line at the start of the input, without its end; -1 when
 * it does not come, or is longer than `limit`. */
static ssize_t body_line(Connection *c, size_t limit, time_t deadline) {
    for (;;) {
        char *end = c->input.len ? memmem(c->input.data, c->input.len, "\r\n", 2) : 0;
        if (end) return (size_t)(end - c->input.data) <= limit ? end - c->input.data : -1;
        /* One more than `limit`: the `\r` of the line end may come first. */
        if (c->input.len > limit + 1 || !more(c, deadline)) return -1;
    }
}

/* The next bytes of the body into `to`; 0 at its end, or minus the status that
 * rejects the request. Chunk framing is read strictly: no extensions, no bare
 * line feeds. */
static ssize_t body_read(Connection *c, char *to, size_t n, time_t deadline) {
    Body *b = &c->body;
    int status = 400;
    if (b->failed) return -400;
    if (b->done) return 0;
    if (!proceed(c)) goto failed;
    if (b->chunked && !b->left) {
        ssize_t length;
        if (b->after) {
            if (body_line(c, 0, deadline) != 0) goto failed;
            consume(&c->input, 2);
        }
        if ((length = body_line(c, CHUNK_LINE, deadline)) < 1) goto failed;
        size_t size = 0;
        for (ssize_t i = 0; i < length; i++) {
            char d = c->input.data[i];
            int value = d >= '0' && d <= '9' ? d - '0' : d >= 'a' && d <= 'f' ? d - 'a' + 10
                        : d >= 'A' && d <= 'F' ? d - 'A' + 10 : -1;
            if (value < 0) goto failed;
            size = size * 16 + (size_t)value;
            if (size > (size_t)c->server->limit - b->total) { status = 413; goto failed; }
        }
        consume(&c->input, (size_t)length + 2);
        b->total += size;
        b->left = size;
        b->after = true;
        if (!size) {
            /* Trailers are read and dropped. */
            for (size_t read = 0;;) {
                if ((length = body_line(c, HEAD_LIMIT, deadline)) < 0 || (read += (size_t)length) > HEAD_LIMIT)
                    goto failed;
                consume(&c->input, (size_t)length + 2);
                if (!length) break;
            }
            b->done = true;
            return 0;
        }
    }
    if (!c->input.len && !more(c, deadline)) goto failed;
    if (n > b->left) n = b->left;
    if (n > c->input.len) n = c->input.len;
    memcpy(to, c->input.data, n);
    consume(&c->input, n);
    b->left -= n;
    if (!b->chunked && !b->left) b->done = true;
    return (ssize_t)n;
failed:
    b->failed = true;
    return -status;
}

/* Builds the HttpRequest record from the start of the input, which keeps what
 * follows it. Returns 0, the status that rejects the request, or -1 when the
 * client has nothing more to ask. */
static int read_request(Connection *c, Val *out, bool *keep) {
    time_t deadline = time(0) + c->server->timeout;
    char *head_end = 0;
    int status = 400;
    Val headers = ray_map_new(&ray_type_text);
    while (!(head_end = c->input.data ? memmem(c->input.data, c->input.len, "\r\n\r\n", 4) : 0)) {
        if (c->input.len > HEAD_LIMIT) { status = 431; goto rejected; }
        if (!more(c, deadline)) {
            if (!c->input.len) status = -1;
            goto rejected;
        }
    }
    const char *input = c->input.data;
    size_t head = (size_t)(head_end - input) + 4;
    if (head > HEAD_LIMIT) { status = 431; goto rejected; }

    char *line_end = memmem(input, head, "\r\n", 2);
    char *first_space = memchr(input, ' ', (size_t)(line_end - input));
    if (!first_space) goto rejected;
    char *target = first_space + 1;
    char *second_space = memchr(target, ' ', (size_t)(line_end - target));
    if (!second_space || first_space == input || *target != '/' || strncmp(second_space + 1, "HTTP/1.", 7))
        goto rejected;
    c->modern = second_space[8] != '0';
    *keep = c->modern; /* HTTP/1.0 closes unless asked */

    size_t content = 0;
    bool has_length = false, chunked = false, awaited = false;
    for (char *line = line_end + 2; line < head_end;) {
        char *end = memmem(line, (size_t)(input + head - line), "\r\n", 2);
        size_t n = (size_t)(end - line);
        /* A lone line end could be a second header to a proxy in front. */
        if (memchr(line, '\n', n) || memchr(line, '\r', n)) goto rejected;
        /* Ambiguous framing is how requests get smuggled: reject it. */
        if (!strncasecmp(line, "content-length:", 15)) {
            if (has_length || chunked) goto rejected;
            has_length = true;
            char *digits = line + 15;
            while (*digits == ' ') digits++;
            if (digits >= end) goto rejected;
            for (; digits < end; digits++) {
                if (*digits < '0' || *digits > '9') goto rejected;
                content = content * 10 + (size_t)(*digits - '0');
                if (content > (size_t)c->server->limit) { status = 413; goto rejected; }
            }
        }
        if (!strncasecmp(line, "transfer-encoding:", 18)) {
            if (has_length || chunked || !c->modern) goto rejected;
            char *value = line + 18, *last = end;
            while (value < last && (*value == ' ' || *value == '\t')) value++;
            while (last > value && (last[-1] == ' ' || last[-1] == '\t')) last--;
            if (last - value != 7 || strncasecmp(value, "chunked", 7)) { status = 501; goto rejected; }
            chunked = true;
        }
        if (!strncasecmp(line, "expect:", 7) && mentions(line + 7, n - 7, "100-continue")) awaited = c->modern;
        if (!strncasecmp(line, "connection:", 11)) {
            if (mentions(line + 11, n - 11, "close")) *keep = false;
            else if (mentions(line + 11, n - 11, "keep-alive")) *keep = true;
        }
        if (!ray_header_add(headers, line, n)) goto rejected;
        line = end + 2;
    }
    c->body = (Body){ .chunked = chunked, .left = content, .done = !chunked && !content };
    c->body.awaited = awaited && !c->body.done;

    size_t method_length = (size_t)(first_space - input);
    const char *path = target;
    const char *query = memchr(path, '?', (size_t)(second_space - path));
    Val method = ray_text(input, (int64_t)method_length);
    Val where = ray_text(path, (query ? query : second_space) - path);
    Val asked = query ? ray_text(query + 1, second_space - query - 1) : ray_text("", 0);
    consume(&c->input, head);

    Buffer body = {0};
    if (!c->server->streaming) {
        char part[16384];
        ssize_t n;
        while ((n = body_read(c, part, sizeof part, deadline)) > 0) ray_buffer_add(&body, part, (size_t)n);
        if (n < 0) {
            status = (int)-n;
            ray_free(body.data);
            ray_release(method, &ray_type_text);
            ray_release(where, &ray_type_text);
            ray_release(asked, &ray_type_text);
            goto rejected;
        }
    }
    Val request = ray_record(5);
    Val *f = PTR(Record, request)->fields;
    f[0] = method;
    f[1] = where;
    f[2] = asked;
    f[3] = headers;
    f[4] = ray_text(body.data ? body.data : "", (int64_t)body.len);
    ray_free(body.data);
    *out = request;
    return 0;

rejected:
    ray_release(headers, &ray_type_headers);
    return status;
}

static void reply_head(Buffer *out, Val reply) {
    Val *f = PTR(Record, reply)->fields;
    int64_t status = f[0] >= 100 && f[0] <= 599 ? f[0] : 500;
    const Map *headers = PTR(Map, f[1]);
    char line[96];
    snprintf(line, sizeof line, "HTTP/1.1 %d %s\r\n", (int)status, reason((int)status));
    ray_buffer_str(out, line);
    for (int64_t i = 0; i < headers->used; i++) {
        if (!ray_entry(headers, i)) continue;
        const Text *name = PTR(Text, headers->keys[i]), *value = PTR(Text, headers->values[i]);
        /* Framing is ours; anything that could split the response is dropped. */
        if (!ray_header_valid(name, value) || !strcasecmp(name->data, "content-length") ||
            !strcasecmp(name->data, "connection") || !strcasecmp(name->data, "transfer-encoding"))
            continue;
        ray_buffer_add(out, name->data, (size_t)name->len);
        ray_buffer_str(out, ": ");
        ray_buffer_add(out, value->data, (size_t)value->len);
        ray_buffer_str(out, "\r\n");
    }
}

static bool send_reply(const Connection *c, Val reply, bool keep, bool head_only) {
    const Text *body = PTR(Text, PTR(Record, reply)->fields[2]);
    Buffer out = {0};
    char line[96];
    reply_head(&out, reply);
    snprintf(line, sizeof line, "Content-Length: %lld\r\nConnection: %s\r\n\r\n", (long long)body->len,
             keep ? "keep-alive" : "close");
    ray_buffer_str(&out, line);
    if (!head_only) ray_buffer_add(&out, body->data, (size_t)body->len);
    bool sent = send_all(c, out.data, out.len);
    ray_free(out.data);
    return sent;
}

/* A reply sent in parts. The handle outlives the connection if the program
 * keeps it, so `connection` is cleared when the reply ends. */
struct Writer {
    Handle handle;
    pthread_mutex_t lock;
    Connection *connection;
    bool chunked, failed;
};

static const RayType closure_type = { K_FUNCTION, "function", 0, 0, 0, 0 };

/* What is to run once a reply is sent travels inside its body: an empty text,
 * so the reply stays an ordinary one wherever the program takes it. The text
 * holds what it is for, the function, and a string the server needs with it. */
enum { PARKED_STREAM = 1, PARKED_WEBSOCKET };

static Val parked_reply(char kind, int64_t status, Val headers, Val function, const char *extra) {
    size_t n = strlen(extra) + 1;
    ray_retain(function);
    ray_retain(headers);
    Text *body = ray_alloc(sizeof(Text) + 8 + sizeof function + n);
    *body = (Text){ .rc = 1, .cursor = RAY_PARKED };
    body->data[0] = 0;
    body->data[1] = kind;
    memcpy(body->data + 8, &function, sizeof function);
    memcpy(body->data + 8 + sizeof function, extra, n);
    Val reply = ray_record(3);
    PTR(Record, reply)->fields[0] = status;
    PTR(Record, reply)->fields[1] = headers;
    PTR(Record, reply)->fields[2] = VAL(body);
    return reply;
}

/* The function of that kind parked in `reply`, or 0. */
static Val parked(Val reply, char kind, const char **extra) {
    const Text *body = PTR(Text, PTR(Record, reply)->fields[2]);
    if (body->len || body->cursor != RAY_PARKED || body->data[1] != kind) return 0;
    Val function;
    memcpy(&function, body->data + 8, sizeof function);
    if (extra) *extra = body->data + 8 + sizeof function;
    return function;
}

Val ray_http_stream(int64_t status, Val headers, Val write) {
    return parked_reply(PARKED_STREAM, status, headers, write, "");
}

/* `websockets.accept`: the 101 that hands the connection to `handler`. */
Val ray_websockets_switching(Val headers, Val key, Val handler) {
    return parked_reply(PARKED_WEBSOCKET, 101, headers, handler, PTR(Text, key)->data);
}

static Val writer_of(Val reply) { return parked(reply, PARKED_STREAM, 0); }

static void close_writer(Handle *h) { pthread_mutex_destroy(&((Writer *)h)->lock); }

Val ray_http_write(Val writer, Val data, Val *error) {
    Writer *w = PTR(Writer, writer);
    const Text *text = PTR(Text, data);
    const char *why = 0;
    pthread_mutex_lock(&w->lock);
    if (!w->connection) {
        why = "the reply has ended";
    } else if (w->failed) {
        why = "could not send";
    } else if (text->len) { /* an empty chunk would end the reply */
        char size[24];
        snprintf(size, sizeof size, "%llx\r\n", (unsigned long long)text->len);
        w->failed = (w->chunked && !send_all(w->connection, size, strlen(size))) ||
                    !send_all(w->connection, ray_data(text), (size_t)text->len) ||
                    (w->chunked && !send_all(w->connection, "\r\n", 2));
        if (w->failed) why = "could not send";
    }
    pthread_mutex_unlock(&w->lock);
    return why ? ray_status_error(why, error) : 0;
}

/* The next part of the request's body, in a server that streams them. */
Val ray_http_receivePart(Val request, int64_t limit, Val *error) {
    (void)request;
    Connection *c = current;
    if (!c || !c->server->streaming)
        return ray_status_error("only the handler of a server with `streaming: true` receives parts", error);
    if (limit < 1 || limit > (16 << 20)) return ray_status_error("the limit must be between 1 and 16 MiB", error);
    char *part = ray_alloc((size_t)limit);
    if (c->writer) pthread_mutex_lock(&c->writer->lock);
    ssize_t n = body_read(c, part, (size_t)limit, time(0) + c->server->timeout);
    if (c->writer) pthread_mutex_unlock(&c->writer->lock);
    Val out = 0;
    if (n > 0) out = ray_box(ray_text(part, n));
    ray_free(part);
    if (n == -413) return ray_status_error("the request body is larger than the limit", error);
    if (n < 0) return ray_status_error("could not receive the request body", error);
    return out;
}

typedef void (*Write)(Val closure, Val writer);

/* Sends the head and runs the function that writes the body. False when the
 * connection cannot be used again. */
static bool send_stream(Connection *c, Val reply, bool keep, bool head_only) {
    Val write = writer_of(reply); /* the reply keeps it */
    int64_t status = PTR(Record, reply)->fields[0];
    bool empty = head_only || status == 204 || status == 304 || status < 200;
    /* A 304 and a HEAD announce chunks they never send: close rather than guess. */
    if (!c->modern || (empty && status != 204)) keep = false;
    Buffer out = {0};
    reply_head(&out, reply);
    if (c->modern && status != 204 && status >= 200) ray_buffer_str(&out, "Transfer-Encoding: chunked\r\n");
    ray_buffer_str(&out, keep ? "Connection: keep-alive\r\n\r\n" : "Connection: close\r\n\r\n");
    /* The writer may receive the body: nothing may follow the head but chunks. */
    bool sent = (empty || proceed(c)) && send_all(c, out.data, out.len);
    ray_free(out.data);
    if (!sent || empty) return sent && keep;

    Writer *w = ray_alloc(sizeof *w);
    *w = (Writer){ .handle = { 1, close_writer, -1 }, .connection = c, .chunked = c->modern };
    pthread_mutex_init(&w->lock, 0);
    static const RayType writer_type = { K_HANDLE, "Writer", 0, 0, 0, 0 };
    ray_retain(VAL(w));
    c->writer = w;
    jmp_buf back;
    jmp_buf *outer = ray_recovery;
    volatile bool panicked = false;
    if (setjmp(back)) {
        panicked = true;
    } else {
        ray_recovery = &back;
        Write code = (Write)(intptr_t)PTR(Record, write)->fields[0];
        code(write, VAL(w)); /* takes the writer */
    }
    ray_recovery = outer;
    pthread_mutex_lock(&w->lock);
    w->connection = 0;
    bool complete = !panicked && !w->failed;
    pthread_mutex_unlock(&w->lock);
    c->writer = 0;
    ray_release(VAL(w), &writer_type);
    /* Without the last chunk the client knows the reply was cut short. */
    if (complete && c->modern) complete = send_all(c, "0\r\n\r\n", 5);
    return complete && keep;
}

/* A header that could split the response would otherwise vanish from it. */
static bool sendable(Val reply) {
    const Map *headers = PTR(Map, PTR(Record, reply)->fields[1]);
    for (int64_t i = 0; i < headers->used; i++) {
        if (!ray_entry(headers, i)) continue;
        const Text *name = PTR(Text, headers->keys[i]);
        if (ray_header_valid(name, PTR(Text, headers->values[i]))) continue;
        fprintf(stderr, "http: invalid reply header `%.*s`, answered 500\n", (int)strcspn(name->data, "\r\n"),
                name->data);
        return false;
    }
    return true;
}

/* The handler's reply, or 0 if it panicked. */
static Val answer(Server *server, Val request) {
    jmp_buf back;
    jmp_buf *outer = ray_recovery;
    if (setjmp(back)) {
        /* `ray_panic` already released what the request owned. */
        ray_recovery = outer;
        return 0;
    }
    ray_recovery = &back;
    Handler code = (Handler)(intptr_t)PTR(Record, server->handler)->fields[0];
    Val reply = code(server->handler, request); /* takes the request */
    ray_recovery = outer;
    return reply;
}

static void *serve(void *argument) {
    Connection *c = argument;
    Server *server = c->server;
    ray_guard_stack();
    if (server->tls) c->tls = ray_tls_accept(server->tls, c->socket);
    for (int served = 0; (!server->tls || c->tls) && served < REQUESTS_PER_CONNECTION; served++) {
        Val request;
        bool keep = false;
        if (!c->input.len && !next_request(c)) break;
        int status = read_request(c, &request, &keep);
        if (status) {
            if (status > 0) respond_status(c, status);
            break;
        }
        current = c;
        const Text *method = PTR(Text, PTR(Record, request)->fields[0]);
        bool head_only = !strcmp(method->data, "HEAD");
        Val reply = answer(server, request);
        if (!reply) {
            respond_status(c, 500);
            break;
        }
        const char *key = 0;
        Val handler = parked(reply, PARKED_WEBSOCKET, &key);
        if (handler && PTR(Record, reply)->fields[0] == 101) {
            ray_retain(handler);
            char *kept = strdup(key);
            ray_release(reply, &reply_type);
            /* The connection is the socket's from here on. */
            current = 0;
            ray_websocket_run(c->socket, c->tls, c->input.data, c->input.len, kept ? kept : "", handler);
            free(kept);
            ray_free(c->input.data);
            sem_post(&server->slots);
            free(c);
            __atomic_sub_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
            return 0;
        }
        if (!sendable(reply)) {
            ray_release(reply, &reply_type);
            respond_status(c, 500);
            break;
        }
        /* What is left of a body nobody received cannot be told from a request. */
        keep = keep && c->body.done && served + 1 < REQUESTS_PER_CONNECTION && !__atomic_load_n(&server->stopping, __ATOMIC_RELAXED);
        bool again = writer_of(reply) ? send_stream(c, reply, keep, head_only)
                                      : send_reply(c, reply, keep, head_only) && keep;
        ray_release(reply, &reply_type);
        if (!again) break;
    }
    current = 0;
    ray_free(c->input.data);
    if (c->tls) ray_tls_close(c->tls);
    /* Read what the client still has to say, so it gets the answer. */
    shutdown(c->socket, SHUT_WR);
    char rest[4096];
    for (int i = 0; i < 16; i++) {
        /* A stopping server does not wait for a client that keeps it open. */
        int flags = __atomic_load_n(&server->stopping, __ATOMIC_RELAXED) ? MSG_DONTWAIT : 0;
        if (recv(c->socket, rest, sizeof rest, flags) <= 0) break;
    }
    close(c->socket);
    sem_post(&server->slots);
    free(c);
    __atomic_sub_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
    return 0;
}

/* Waits for every connection to end; false if `seconds` pass first. Zero waits
 * without limit. */
static bool drain(Server *server, int seconds) {
    struct timespec until;
    clock_gettime(CLOCK_REALTIME, &until);
    until.tv_sec += seconds;
    for (int i = 0; i < CONNECTIONS; i++)
        while (seconds ? sem_timedwait(&server->slots, &until) : sem_wait(&server->slots))
            if (errno != EINTR) return false;
    return true;
}

/* Returns when it cannot listen, the task is cancelled, or a signal asks the
 * process to stop; only the last is not an error. */
static Val listen_on(Val address, int64_t port, void *tls, Val handler, int64_t timeout, Val ready, int64_t limit,
                     bool streaming, Val *error) {
    if (limit < 0 || limit > BODY_MAXIMUM) return ray_status_error("the limit must be between 0 and 1 TiB", error);
    if (timeout < 1 || timeout > 3600000) return ray_status_error("the timeout must be between 1 and 3600000", error);
    if (port < 1 || port > 65535) return ray_status_error("the port must be between 1 and 65535", error);
    char service[16];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM, .ai_flags = AI_PASSIVE }, *found;
    int code = getaddrinfo(PTR(Text, address)->data, service, &hints, &found);
    if (code) return ray_status_error(gai_strerror(code), error);
    int listener = socket(found->ai_family, found->ai_socktype | SOCK_CLOEXEC, found->ai_protocol);
    int yes = 1;
    if (listener >= 0) setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
    if (listener < 0 || bind(listener, found->ai_addr, found->ai_addrlen) || listen(listener, 128)) {
        const char *message = strerror(errno);
        freeaddrinfo(found);
        if (listener >= 0) close(listener);
        return ray_status_error(message, error);
    }
    freeaddrinfo(found);
    /* Abandoning the task here would leave the port open. */
    ray_shielded++;
    ((void (*)(Val))(intptr_t)PTR(Record, ready)->fields[0])(ready);
    ray_shielded--;

    ray_start_threads();
    Server *server = ray_alloc(sizeof *server);
    *server = (Server){ .handler = handler, .tls = tls, .timeout = (timeout + 999) / 1000,
                        .limit = limit, .streaming = streaming };
    sem_init(&server->slots, 0, CONNECTIONS);
    signal(SIGPIPE, SIG_IGN);
    watch_signals();
    /* Connections and what they start leave the signals to this thread. */
    sigset_t stops, previous;
    sigemptyset(&stops);
    for (int i = 0; i < 2; i++) sigaddset(&stops, stop_signals[i]);
    fflush(stdout);
    while (!ray_cancelled() && !stop_asked()) {
        struct pollfd ready = { listener, POLLIN, 0 };
        if (poll(&ready, 1, 200) <= 0) continue;
        int socket = accept4(listener, 0, 0, SOCK_CLOEXEC);
        if (socket < 0) continue;
        struct timeval idle = { 10, 0 };
        setsockopt(socket, SOL_SOCKET, SO_RCVTIMEO, &idle, sizeof idle);
        setsockopt(socket, SOL_SOCKET, SO_SNDTIMEO, &idle, sizeof idle);
        bool free_slot = false;
        while (!free_slot && !ray_cancelled() && !stop_asked()) {
            struct timespec until;
            clock_gettime(CLOCK_REALTIME, &until);
            until.tv_sec++;
            free_slot = !sem_timedwait(&server->slots, &until);
        }
        if (!free_slot) {
            close(socket);
            break;
        }
        Connection *c = malloc(sizeof *c);
        if (!c) { close(socket); sem_post(&server->slots); continue; }
        *c = (Connection){ .socket = socket, .server = server };
        pthread_t thread;
        __atomic_add_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
        pthread_sigmask(SIG_BLOCK, &stops, &previous);
        int failed = pthread_create(&thread, 0, serve, c);
        pthread_sigmask(SIG_SETMASK, &previous, 0);
        if (failed) serve(c);
        else pthread_detach(thread);
    }
    close(listener);
    __atomic_store_n(&server->stopping, true, __ATOMIC_RELAXED);
    ray_websockets_stop();
    bool asked = !ray_cancelled() && stop_asked();
    if (drain(server, asked ? GRACE_SECONDS : 0)) {
        sem_destroy(&server->slots);
        ray_tls_context_free(server->tls);
        ray_free(server);
    } else {
        ray_retain(handler); /* the connections left behind still use both */
    }
    unwatch_signals();
    return asked ? 0 : ray_status_error("cancelled: another task failed", error);
}

Val ray_http_serve(Val address, int64_t port, Val handler, int64_t timeout, Val ready, int64_t limit,
                    int64_t streaming, Val *error) {
    return listen_on(address, port, 0, handler, timeout, ready, limit, streaming, error);
}

Val ray_http_serveSecure(Val address, int64_t port, Val certificate, Val key, Val handler, int64_t timeout,
                          Val ready, int64_t limit, int64_t streaming, Val *error) {
    const char *why = 0;
    void *tls = ray_tls_server(PTR(Text, certificate)->data, PTR(Text, key)->data, &why);
    if (!tls) return ray_status_error(why, error);
    return listen_on(address, port, tls, handler, timeout, ready, limit, streaming, error);
}
