/* The `net` library: TCP clients, with TLS through OpenSSL when asked. */
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <unistd.h>
#include "rose.h"

#define RECEIVE_LIMIT (16 << 20)

typedef struct {
    Handle handle;
    void *tls; /* SSL, or null for plain TCP */
    /* OpenSSL allows one thread at a time on a session. */
    pthread_mutex_t lock;
    bool closed;
} Connection;

static struct {
    const void *(*method)(void);
    void *(*context)(const void *);
    int (*default_paths)(void *);
    void (*verify)(void *, int, void *);
    long (*context_set)(void *, int, long, void *);
    void *(*session)(void *);
    int (*descriptor)(void *, int);
    int (*expect_host)(void *, const char *);
    void *(*parameters)(void *);
    int (*expect_ip)(void *, const char *);
    long (*set)(void *, int, long, void *);
    int (*connect)(void *);
    int (*read)(void *, void *, int);
    int (*pending)(const void *);
    int (*write)(void *, const void *, int);
    int (*shutdown)(void *);
    void (*free)(void *);
} ssl;

static void *context;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libssl.so.3", RTLD_NOW);
    if (!lib) return;
    *(void **)&ssl.method = dlsym(lib, "TLS_client_method");
    *(void **)&ssl.context = dlsym(lib, "SSL_CTX_new");
    *(void **)&ssl.default_paths = dlsym(lib, "SSL_CTX_set_default_verify_paths");
    *(void **)&ssl.verify = dlsym(lib, "SSL_CTX_set_verify");
    *(void **)&ssl.context_set = dlsym(lib, "SSL_CTX_ctrl");
    *(void **)&ssl.session = dlsym(lib, "SSL_new");
    *(void **)&ssl.descriptor = dlsym(lib, "SSL_set_fd");
    *(void **)&ssl.expect_host = dlsym(lib, "SSL_set1_host");
    *(void **)&ssl.parameters = dlsym(lib, "SSL_get0_param");
    *(void **)&ssl.expect_ip = dlsym(RTLD_DEFAULT, "X509_VERIFY_PARAM_set1_ip_asc");
    if (!ssl.expect_ip) *(void **)&ssl.expect_ip = dlsym(lib, "X509_VERIFY_PARAM_set1_ip_asc");
    *(void **)&ssl.set = dlsym(lib, "SSL_ctrl");
    *(void **)&ssl.connect = dlsym(lib, "SSL_connect");
    *(void **)&ssl.read = dlsym(lib, "SSL_read");
    *(void **)&ssl.pending = dlsym(lib, "SSL_pending");
    *(void **)&ssl.write = dlsym(lib, "SSL_write");
    *(void **)&ssl.shutdown = dlsym(lib, "SSL_shutdown");
    *(void **)&ssl.free = dlsym(lib, "SSL_free");
    if (!ssl.method || !ssl.context || !ssl.session || !ssl.expect_host || !ssl.expect_ip || !ssl.connect) return;
    context = ssl.context(ssl.method());
    if (!context) return;
    ssl.default_paths(context);
    ssl.verify(context, 1 /* SSL_VERIFY_PEER */, 0);
    ssl.context_set(context, 123 /* minimum protocol */, 0x0303 /* TLS 1.2 */, 0);
    signal(SIGPIPE, SIG_IGN); /* OpenSSL writes with plain `write` */
}

static Val failure(const char *message, Val *error) {
    Val out = rose_record(1);
    PTR(Record, out)->fields[0] = rose_cstring(message);
    *error = out;
    return 0;
}

/* Runs when the last reference goes, so no other task can be using it. */
static void release_connection(Handle *h) {
    Connection *c = (Connection *)h;
    if (c->tls) {
        ssl.shutdown(c->tls);
        ssl.free(c->tls);
    }
    if (h->descriptor >= 0) close((int)h->descriptor);
    pthread_mutex_destroy(&c->lock);
}

/* Connects without waiting longer than `timeout` milliseconds. */
static int connect_within(const struct addrinfo *a, int timeout) {
    int s = socket(a->ai_family, a->ai_socktype | SOCK_CLOEXEC, a->ai_protocol);
    if (s < 0) return -1;
    int flags = fcntl(s, F_GETFL);
    fcntl(s, F_SETFL, flags | O_NONBLOCK);
    if (connect(s, a->ai_addr, a->ai_addrlen)) {
        struct pollfd ready = { s, POLLOUT, 0 };
        int code = errno;
        socklen_t size = sizeof code;
        if (code == EINPROGRESS && poll(&ready, 1, timeout) == 1) getsockopt(s, SOL_SOCKET, SO_ERROR, &code, &size);
        else if (code == EINPROGRESS) code = ETIMEDOUT;
        if (code) {
            close(s);
            errno = code;
            return -1;
        }
    }
    fcntl(s, F_SETFL, flags);
    struct timeval limit = { timeout / 1000, (timeout % 1000) * 1000 };
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof limit);
    setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &limit, sizeof limit);
    return s;
}

/* The socket, or -1 with `*error` set. `hosts` limits where it may go. */
static int open_socket(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    const Text *name = PTR(Text, host);
    if (rose_cancelled()) return failure("cancelled: another task failed", error), -1;
    if (strlen(name->data) != (size_t)name->len) return failure("invalid host", error), -1;
    bool allowed = !count;
    for (int64_t i = 0; i < count && !allowed; i++) allowed = !strcasecmp(name->data, hosts[i]);
    if (!allowed) return failure("host not allowed by `uses network(...)`", error), -1;
    if (port < 1 || port > 65535) return failure("the port must be between 1 and 65535", error), -1;
    if (timeout < 1 || timeout > 3600000) return failure("the timeout must be between 1 and 3600000", error), -1;
    char service[16];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM }, *found;
    int code = getaddrinfo(name->data, service, &hints, &found);
    if (code) return failure(gai_strerror(code), error), -1;
    int s = -1;
    for (struct addrinfo *a = found; a && s < 0; a = a->ai_next) s = connect_within(a, (int)timeout);
    int why = errno;
    freeaddrinfo(found);
    if (s < 0) failure(strerror(why), error);
    return s;
}

static Val wrap(int socket, void *tls) {
    Connection *c = rose_alloc(sizeof *c);
    *c = (Connection){ .handle = { 1, release_connection, socket }, .tls = tls };
    pthread_mutex_init(&c->lock, 0);
    return VAL(c);
}

/* A TLS session over an open socket whose certificate is for `name`, or 0. */
void *rose_tls_client(int s, const char *name) {
    pthread_once(&once, load);
    if (!context) return 0;
    void *session = ssl.session(context);
    unsigned char address[16];
    bool numeric = inet_pton(AF_INET, name, address) == 1 || inet_pton(AF_INET6, name, address) == 1;
    /* The certificate must be for the name asked for. */
    bool ok = session && ssl.descriptor(session, s) == 1 &&
              (numeric ? ssl.expect_ip(ssl.parameters(session), name) == 1
                       : ssl.expect_host(session, name) == 1 &&
                             ssl.set(session, 55 /* server name */, 0, (void *)name) == 1) &&
              ssl.connect(session) == 1;
    if (ok) return session;
    if (session) ssl.free(session);
    return 0;
}

/* A connected socket to an allowed host, or -1 with `*error` set. */
int rose_dial(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    return open_socket(host, port, timeout, hosts, count, error);
}

Val rose_net_connect(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    int s = open_socket(host, port, timeout, hosts, count, error);
    return s < 0 ? 0 : wrap(s, 0);
}

Val rose_net_secure(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    pthread_once(&once, load);
    if (!context) return failure("could not load libssl.so.3", error);
    int s = open_socket(host, port, timeout, hosts, count, error);
    if (s < 0) return 0;
    const char *name = PTR(Text, host)->data;
    void *session = rose_tls_client(s, name);
    if (!session) {
        close(s);
        return failure("the TLS handshake failed: check the certificate and the host name", error);
    }
    return wrap(s, session);
}

static bool closed(Connection *c) { return __atomic_load_n(&c->closed, __ATOMIC_SEQ_CST); }

/* Waits for something to read without holding the session, so that another
 * task can send or close meanwhile. */
static const char *await(Connection *c) {
    struct timeval limit = { 30, 0 };
    socklen_t size = sizeof limit;
    getsockopt((int)c->handle.descriptor, SOL_SOCKET, SO_RCVTIMEO, &limit, &size);
    for (long left = limit.tv_sec * 1000 + limit.tv_usec / 1000;; left -= 50) {
        if (closed(c)) return "the connection is closed";
        if (rose_cancelled()) return "cancelled: another task failed";
        if (c->tls) {
            pthread_mutex_lock(&c->lock);
            int buffered = ssl.pending(c->tls);
            pthread_mutex_unlock(&c->lock);
            if (buffered > 0) return 0;
        }
        struct pollfd ready = { (int)c->handle.descriptor, POLLIN, 0 };
        if (poll(&ready, 1, 50) != 0) return 0;
        if (left <= 0) return "timed out";
    }
}

Val rose_net_send(Val connection, Val data, Val *error) {
    Connection *c = PTR(Connection, connection);
    if (closed(c)) return failure("the connection is closed", error);
    const char *at = PTR(Text, data)->data;
    size_t left = (size_t)PTR(Text, data)->len;
    while (left) {
        if (rose_cancelled()) return failure("cancelled: another task failed", error);
        ssize_t sent;
        if (c->tls) {
            pthread_mutex_lock(&c->lock);
            sent = ssl.write(c->tls, at, left > (1 << 20) ? 1 << 20 : (int)left);
            pthread_mutex_unlock(&c->lock);
        } else {
            sent = send((int)c->handle.descriptor, at, left, MSG_NOSIGNAL);
        }
        if (sent <= 0) return failure("could not send", error);
        at += sent;
        left -= (size_t)sent;
    }
    return 0;
}

Val rose_net_receive(Val connection, int64_t limit, Val *error) {
    Connection *c = PTR(Connection, connection);
    if (limit < 1 || limit > RECEIVE_LIMIT) return failure("the limit must be between 1 and 16 MiB", error);
    const char *why = await(c);
    if (why) return failure(why, error);
    char *data = rose_alloc((size_t)limit);
    errno = 0;
    ssize_t n;
    if (c->tls) {
        pthread_mutex_lock(&c->lock);
        n = ssl.read(c->tls, data, (int)limit);
        pthread_mutex_unlock(&c->lock);
    } else {
        n = recv((int)c->handle.descriptor, data, (size_t)limit, 0);
    }
    if (n < 0 || (n == 0 && errno == EAGAIN) || (n == 0 && closed(c))) {
        why = closed(c) ? "the connection is closed" : errno == EAGAIN ? "timed out" : "could not receive";
        rose_free(data);
        return failure(why, error);
    }
    Val out = rose_text(data, n);
    rose_free(data);
    return out;
}

Val rose_net_close(Val connection) {
    Connection *c = PTR(Connection, connection);
    /* Wakes a task that is waiting to receive on it. */
    if (!__atomic_exchange_n(&c->closed, true, __ATOMIC_SEQ_CST)) shutdown((int)c->handle.descriptor, SHUT_RDWR);
    return 0;
}

/* The server side, for `http.serveSecure`: one context per certificate. */
static struct {
    const void *(*method)(void);
    int (*chain)(void *, const char *);
    int (*key)(void *, const char *, int);
    int (*check)(const void *);
    int (*accept)(void *);
    int (*error)(const void *, int);
} server_side;

#define HANDSHAKE_SECONDS 10

static pthread_once_t server_once = PTHREAD_ONCE_INIT;

static void load_server(void) {
    pthread_once(&once, load);
    void *lib = dlopen("libssl.so.3", RTLD_NOW);
    if (!lib) return;
    *(void **)&server_side.method = dlsym(lib, "TLS_server_method");
    *(void **)&server_side.chain = dlsym(lib, "SSL_CTX_use_certificate_chain_file");
    *(void **)&server_side.key = dlsym(lib, "SSL_CTX_use_PrivateKey_file");
    *(void **)&server_side.check = dlsym(lib, "SSL_CTX_check_private_key");
    *(void **)&server_side.accept = dlsym(lib, "SSL_accept");
    *(void **)&server_side.error = dlsym(lib, "SSL_get_error");
}

void *rose_tls_server(const char *certificate, const char *key, const char **why) {
    pthread_once(&server_once, load_server);
    if (!context || !server_side.method || !server_side.accept) return *why = "could not load libssl.so.3", (void *)0;
    void *server = ssl.context(server_side.method());
    if (!server) return *why = "could not set up TLS", (void *)0;
    ssl.context_set(server, 123 /* minimum protocol */, 0x0303 /* TLS 1.2 */, 0);
    if (server_side.chain(server, certificate) != 1) return *why = "could not read the certificate", (void *)0;
    if (server_side.key(server, key, 1 /* PEM */) != 1 || server_side.check(server) != 1)
        return *why = "could not read the key, or it is not the certificate's", (void *)0;
    return server;
}

/* The session over an accepted socket, or null if the handshake fails. */
void *rose_tls_accept(void *server, int socket) {
    void *session = ssl.session(server);
    if (!session) return 0;
    ssl.descriptor(session, socket);
    int flags = fcntl(socket, F_GETFL);
    fcntl(socket, F_SETFL, flags | O_NONBLOCK);
    struct timespec started, now;
    clock_gettime(CLOCK_MONOTONIC, &started);
    int done;
    while ((done = server_side.accept(session)) != 1) {
        int wants = server_side.error(session, done);
        clock_gettime(CLOCK_MONOTONIC, &now);
        if ((wants != 2 /* read */ && wants != 3 /* write */) || now.tv_sec - started.tv_sec >= HANDSHAKE_SECONDS) break;
        struct pollfd ready = { socket, wants == 2 ? POLLIN : POLLOUT, 0 };
        poll(&ready, 1, 200);
    }
    fcntl(socket, F_SETFL, flags);
    if (done != 1) return ssl.free(session), (void *)0;
    return session;
}

int rose_tls_read(void *session, void *to, int n) { return ssl.read(session, to, n); }
int rose_tls_write(void *session, const void *from, int n) { return ssl.write(session, from, n); }
void rose_tls_close(void *session) {
    ssl.shutdown(session);
    ssl.free(session);
}
