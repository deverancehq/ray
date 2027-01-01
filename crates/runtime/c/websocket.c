/* WebSocket (RFC 6455), as server through `http.serve` and as client. */
#include <ctype.h>
#include <dlfcn.h>
#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <setjmp.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include "ray.h"

#define MESSAGE_LIMIT (10u << 20)
#define HEAD_LIMIT (16u << 10)
#define GUID "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"

enum { CONTINUATION = 0, TEXT = 1, BINARY = 2, CLOSE = 8, PING = 9, PONG = 10 };

typedef struct {
    Handle handle;
    int socket;
    void *tls;
    bool client;
    bool closed;   /* a close frame was sent, or the connection broke */
    int epoch;     /* of the servers, for one that a server accepted */
    Buffer early;  /* what arrived together with the handshake */
    size_t taken;
    /* OpenSSL allows one thread at a time on a session, and frames must not mix. */
    pthread_mutex_t lock;
    pthread_mutex_t reading;
} Socket;

/* Raised when a server stops: the sockets it accepted stop receiving. */
static int stopped;

static const RayType function_type = { K_FUNCTION, "Function", 0, 0, 0, 0 };
/* What `accept` asked for, until the server has the reply of the handler. */
static _Thread_local Val pending;
static _Thread_local char pending_key[128];

static unsigned char *(*sha1)(const unsigned char *, size_t, unsigned char *);
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libcrypto.so.3", RTLD_NOW);
    if (lib) *(void **)&sha1 = dlsym(lib, "SHA1");
}

static void base64(const unsigned char *from, size_t n, char *to) {
    static const char set[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for (size_t i = 0; i < n; i += 3) {
        unsigned v = (unsigned)from[i] << 16 | (i + 1 < n ? from[i + 1] << 8 : 0) | (i + 2 < n ? from[i + 2] : 0);
        *to++ = set[v >> 18];
        *to++ = set[(v >> 12) & 63];
        *to++ = i + 1 < n ? set[(v >> 6) & 63] : '=';
        *to++ = i + 2 < n ? set[v & 63] : '=';
    }
    *to = 0;
}

/* What the server answers to `key`; false without libcrypto. */
static bool answer_to(const char *key, char out[29]) {
    pthread_once(&once, load);
    if (!sha1) return false;
    char joined[sizeof pending_key + sizeof GUID];
    int n = snprintf(joined, sizeof joined, "%s" GUID, key);
    unsigned char digest[20];
    sha1((const unsigned char *)joined, (size_t)n, digest);
    base64(digest, sizeof digest, out);
    return true;
}

/* One attempt, at most as long as the receive timeout of the socket. */
static ssize_t receive_some(Socket *s, void *to, size_t n) {
    pthread_mutex_lock(&s->lock);
    errno = 0;
    ssize_t got = s->tls ? ray_tls_read(s->tls, to, (int)n) : recv(s->socket, to, n, 0);
    int code = errno;
    pthread_mutex_unlock(&s->lock);
    errno = code;
    return got;
}

static bool over(const Socket *s) {
    return __atomic_load_n(&s->closed, __ATOMIC_SEQ_CST) || ray_cancelled() ||
           (!s->client && s->epoch != __atomic_load_n(&stopped, __ATOMIC_SEQ_CST));
}

/* Exactly `n` bytes, waiting while there is no reason to give up.
 * shortcut: a silent peer is waited for forever; ping it if that matters. */
static bool read_exactly(Socket *s, unsigned char *to, size_t n) {
    while (n) {
        if (s->taken < s->early.len) {
            size_t part = s->early.len - s->taken < n ? s->early.len - s->taken : n;
            memcpy(to, s->early.data + s->taken, part);
            s->taken += part;
            to += part;
            n -= part;
            continue;
        }
        if (over(s)) return false;
        struct pollfd ready = { s->socket, POLLIN, 0 };
        if (!(s->tls && ray_tls_pending(s->tls)) && poll(&ready, 1, 100) <= 0) continue;
        ssize_t got = receive_some(s, to, n);
        if (got > 0) {
            to += got;
            n -= (size_t)got;
        } else if (errno != EAGAIN && errno != EINTR) {
            return false;
        }
    }
    return true;
}

static bool write_all(Socket *s, const void *data, size_t n) {
    const char *from = data;
    while (n) {
        int part = (int)(n < 1 << 20 ? n : 1 << 20);
        ssize_t sent = s->tls ? ray_tls_write(s->tls, from, part) : send(s->socket, from, (size_t)part, MSG_NOSIGNAL);
        if (sent <= 0) return false;
        from += sent;
        n -= (size_t)sent;
    }
    return true;
}

static bool send_frame(Socket *s, int kind, const char *data, size_t n) {
    unsigned char head[14] = { (unsigned char)(0x80 | kind) }, mask[4];
    size_t length = 2;
    if (n < 126) {
        head[1] = (unsigned char)n;
    } else if (n <= 0xFFFF) {
        head[1] = 126;
        head[2] = (unsigned char)(n >> 8);
        head[3] = (unsigned char)n;
        length = 4;
    } else {
        head[1] = 127;
        for (int i = 0; i < 8; i++) head[2 + i] = (unsigned char)((uint64_t)n >> (56 - 8 * i));
        length = 10;
    }
    char *masked = 0;
    /* A client hides what it sends from whatever is in between. */
    if (s->client) {
        if (getrandom(mask, sizeof mask, 0) != sizeof mask) return false;
        head[1] |= 0x80;
        memcpy(head + length, mask, 4);
        length += 4;
        masked = malloc(n ? n : 1);
        if (!masked) return false;
        for (size_t i = 0; i < n; i++) masked[i] = (char)(data[i] ^ mask[i & 3]);
    }
    pthread_mutex_lock(&s->lock);
    bool sent = write_all(s, head, length) && write_all(s, masked ? masked : data, n);
    pthread_mutex_unlock(&s->lock);
    free(masked);
    return sent;
}

/* Says goodbye once; receiving ends from then on. */
static void finish(Socket *s, int code) {
    if (__atomic_exchange_n(&s->closed, true, __ATOMIC_SEQ_CST)) return;
    char body[2] = { (char)(code >> 8), (char)code };
    send_frame(s, CLOSE, body, sizeof body);
    shutdown(s->socket, SHUT_WR);
}

static void destroy(Handle *h) {
    Socket *s = (Socket *)h;
    finish(s, 1000);
    if (s->tls) ray_tls_close(s->tls);
    close(s->socket);
    ray_free(s->early.data);
    pthread_mutex_destroy(&s->lock);
    pthread_mutex_destroy(&s->reading);
}

static Val wrap(int socket, void *tls, bool client, const char *early, size_t n) {
    Socket *s = ray_alloc(sizeof *s);
    *s = (Socket){ .handle = { 1, destroy, -1 }, .socket = socket, .tls = tls, .client = client,
                   .epoch = __atomic_load_n(&stopped, __ATOMIC_SEQ_CST) };
    if (n) {
        s->early.data = ray_alloc(n);
        memcpy(s->early.data, early, n);
        s->early.len = s->early.cap = n;
    }
    pthread_mutex_init(&s->lock, 0);
    pthread_mutex_init(&s->reading, 0);
    struct timeval brief = { 0, 200000 };
    setsockopt(socket, SOL_SOCKET, SO_RCVTIMEO, &brief, sizeof brief);
    return (Val)(intptr_t)s;
}

/* One message of `*type`, or why there is none; 0 with no reason when it was
 * closed. */
static const char *next(Socket *s, Buffer *message, int *type) {
    bool started = false;
    for (;;) {
        unsigned char head[2], extended[8], mask[4] = {0};
        if (!read_exactly(s, head, 2)) return 0;
        bool last = head[0] & 0x80, masked = head[1] & 0x80;
        int kind = head[0] & 0x0F;
        uint64_t n = head[1] & 0x7F;
        /* Only a client masks. */
        if ((head[0] & 0x70) || masked == s->client) return "the other side broke the protocol";
        if (n >= 126) {
            int bytes = n == 126 ? 2 : 8;
            if (!read_exactly(s, extended, (size_t)bytes)) return 0;
            n = 0;
            for (int i = 0; i < bytes; i++) n = n << 8 | extended[i];
        }
        if (kind >= CLOSE && (n > 125 || !last)) return "the other side broke the protocol";
        if (n > MESSAGE_LIMIT || message->len + n > MESSAGE_LIMIT) return "the message is larger than 10 MiB";
        if (masked && !read_exactly(s, mask, 4)) return 0;
        unsigned char *payload = malloc(n ? (size_t)n : 1);
        if (!payload) return "out of memory";
        if (!read_exactly(s, payload, (size_t)n)) {
            free(payload);
            return 0;
        }
        for (uint64_t i = 0; masked && i < n; i++) payload[i] ^= mask[i & 3];
        const char *why = 0;
        if (kind == PING) {
            send_frame(s, PONG, (char *)payload, (size_t)n);
        } else if (kind == CLOSE) {
            free(payload);
            finish(s, 1000);
            return 0;
        } else if ((kind == TEXT || kind == BINARY) && !started) {
            started = true;
            *type = kind;
        } else if (kind != PONG && !(kind == CONTINUATION && started)) {
            why = "the other side broke the protocol";
        }
        if (!why && kind <= BINARY) ray_buffer_add(message, (char *)payload, (size_t)n);
        free(payload);
        if (why) return why;
        if (kind <= BINARY && last) return "";
    }
}

Val ray_websockets_receive(Val socket, Val *error) {
    Socket *s = PTR(Socket, socket);
    Buffer message = {0};
    pthread_mutex_lock(&s->reading);
    int type = TEXT;
    const char *why = next(s, &message, &type);
    pthread_mutex_unlock(&s->reading);
    if (why && !*why && type == TEXT && !ray_utf8(message.data, (int64_t)message.len))
        why = "a text message is not valid UTF-8";
    Val out = 0;
    if (why && !*why) {
        /* `Message?`: `TextMessage(text)` or `BinaryMessage(data)`. */
        Val value = ray_record(2);
        PTR(Record, value)->fields[0] = type == BINARY;
        PTR(Record, value)->fields[1] = ray_text(message.data ? message.data : "", (int64_t)message.len);
        out = ray_box(value);
    } else if (why) {
        finish(s, 1002);
        out = ray_error(why, error);
    } else if (ray_cancelled()) {
        out = ray_error("cancelled: another task failed", error);
    }
    ray_free(message.data);
    return out;
}

/* `Text` and `Bytes` have one layout. */
static Val send_message(Val socket, int kind, Val message, Val *error) {
    Socket *s = PTR(Socket, socket);
    Text *text = PTR(Text, message);
    if (__atomic_load_n(&s->closed, __ATOMIC_SEQ_CST)) return ray_error("the socket is closed", error);
    if (!send_frame(s, kind, text->data, (size_t)text->len)) return ray_error("could not send", error);
    return 0;
}

Val ray_websockets_send(Val socket, Val message, Val *error) { return send_message(socket, TEXT, message, error); }

Val ray_websockets_sendBytes(Val socket, Val data, Val *error) { return send_message(socket, BINARY, data, error); }

Val ray_websockets_close(Val socket) {
    finish(PTR(Socket, socket), 1000);
    return 0;
}

Val ray_websockets_remember(Val key, Val handler) {
    ray_websocket_forget();
    if ((size_t)PTR(Text, key)->len >= sizeof pending_key) return 0;
    strcpy(pending_key, PTR(Text, key)->data);
    ray_retain(handler);
    pending = handler;
    return 0;
}

void ray_websocket_forget(void) {
    if (pending) ray_release(pending, &function_type);
    pending = 0;
}

bool ray_websocket_pending(void) { return pending != 0; }

void ray_websockets_stop(void) { __atomic_add_fetch(&stopped, 1, __ATOMIC_SEQ_CST); }

typedef Val (*Handler)(Val closure, Val socket);

/* Takes over the connection of the request and runs the handler on it. */
void ray_websocket_run(int socket, void *tls, const char *early, size_t n) {
    Val handler = pending;
    pending = 0;
    char accept[29], head[160];
    if (!answer_to(pending_key, accept)) {
        ray_release(handler, &function_type);
        if (tls) ray_tls_close(tls);
        close(socket);
        return;
    }
    Val value = wrap(socket, tls, false, early, n);
    Socket *s = PTR(Socket, value);
    int length = snprintf(head, sizeof head,
                          "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\n"
                          "sec-websocket-accept: %s\r\n\r\n",
                          accept);
    if (write_all(s, head, (size_t)length)) {
        jmp_buf back;
        jmp_buf *outer = ray_recovery;
        if (setjmp(back)) {
            /* shortcut: what the handler had allocated is lost with it. */
            finish(s, 1011);
        } else {
            ray_recovery = &back;
            ray_retain(value); /* the handler takes one */
            ((Handler)(intptr_t)PTR(Record, handler)->fields[0])(handler, value);
            finish(s, 1000);
        }
        ray_recovery = outer;
    }
    ray_release(handler, &function_type);
    static const RayType socket_type = { K_HANDLE, "Socket", 0, 0, 0, 0 };
    ray_release(value, &socket_type);
}

/* Reads the answer to the handshake; why it is not an upgrade, or null. */
static const char *upgraded(Socket *s, const char *expected) {
    char head[HEAD_LIMIT + 1];
    size_t length = 0;
    time_t deadline = time(0) + 30;
    while (length < HEAD_LIMIT) {
        if (time(0) > deadline || ray_cancelled()) return "the server did not answer";
        ssize_t got = receive_some(s, head + length, 1);
        if (got > 0) length += (size_t)got;
        else if (errno != EAGAIN && errno != EINTR) return "the server closed the connection";
        if (length >= 4 && !memcmp(head + length - 4, "\r\n\r\n", 4)) break;
    }
    head[length] = 0;
    if (strncmp(head, "HTTP/1.1 101", 12)) return "the server did not accept a WebSocket";
    for (char *c = head; *c && c < head + length; c++) {
        if (strncasecmp(c, "\r\nsec-websocket-accept:", 23)) continue;
        c += 23;
        while (*c == ' ') c++;
        if (!strncmp(c, expected, 28)) return 0;
        break;
    }
    return "the server did not prove it speaks WebSocket";
}

Val ray_websockets_connect(Val url, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    ray_refuse_unfaked(PTR(Text, url)->data);
    const char *at = PTR(Text, url)->data;
    bool secure = !strncmp(at, "wss://", 6);
    if (!secure && strncmp(at, "ws://", 5)) return ray_error("the address starts with ws:// or wss://", error);
    at += secure ? 6 : 5;
    /* A space or a line ending would add to the request. */
    for (int64_t i = 0; i < PTR(Text, url)->len; i++)
        if ((unsigned char)PTR(Text, url)->data[i] <= ' ') return ray_error("the address has spaces", error);
    size_t authority = strcspn(at, "/?#");
    const char *path = at + authority;
    char host[256];
    if (!authority || authority >= sizeof host || memchr(at, '@', authority))
        return ray_error("the address has no usable host", error);
    memcpy(host, at, authority);
    host[authority] = 0;
    char written[256];
    strcpy(written, host);
    int port = secure ? 443 : 80;
    char *colon = strrchr(host, ':');
    if (colon && !strchr(colon, ']')) {
        port = atoi(colon + 1);
        *colon = 0;
    }
    char *name = host;
    if (*name == '[' && name[strlen(name) - 1] == ']') {
        name[strlen(name) - 1] = 0;
        name++;
    }
    Val named = ray_cstring(name);
    int socket = ray_dial(named, port, timeout, hosts, count, error);
    static const RayType text_type = { K_TEXT, "Text", 0, 0, 0, 0 };
    ray_release(named, &text_type);
    if (socket < 0) return 0;
    void *tls = 0;
    if (secure && !(tls = ray_tls_client(socket, name))) {
        close(socket);
        return ray_error("the TLS handshake failed: check the certificate and the host name", error);
    }
    Val value = wrap(socket, tls, true, 0, 0);
    Socket *s = PTR(Socket, value);
    unsigned char random[16];
    char key[25], expected[29];
    if (getrandom(random, sizeof random, 0) != sizeof random) random[0] = 0;
    base64(random, sizeof random, key);
    Buffer request = {0};
    const char *parts[] = { "GET ", *path == '/' ? "" : "/", path, " HTTP/1.1\r\nhost: ", written,
                            "\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-version: 13\r\n"
                            "sec-websocket-key: ",
                            key, "\r\n\r\n" };
    for (size_t i = 0; i < sizeof parts / sizeof *parts; i++) {
        /* What follows `#` is not sent. */
        size_t n = i == 2 ? strcspn(path, "#") : strlen(parts[i]);
        ray_buffer_add(&request, parts[i], n);
    }
    const char *why = 0;
    if (!answer_to(key, expected)) why = "could not load libcrypto.so.3";
    else if (!write_all(s, request.data, request.len)) why = "could not send";
    else why = upgraded(s, expected);
    ray_free(request.data);
    if (why) {
        __atomic_store_n(&s->closed, true, __ATOMIC_SEQ_CST);
        static const RayType socket_type = { K_HANDLE, "Socket", 0, 0, 0, 0 };
        ray_release(value, &socket_type);
        return ray_error(why, error);
    }
    return value;
}
