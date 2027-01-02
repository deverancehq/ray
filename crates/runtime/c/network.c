/* The `network` library: TCP and Unix domain sockets, UDP, and TLS through OpenSSL
 * when asked. */
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include "ray.h"

#define RECEIVE_LIMIT (16 << 20)

typedef struct {
    Handle handle;
    void *tls; /* SSL, or null for plain TCP */
    /* OpenSSL allows one thread at a time on a session. */
    pthread_mutex_t lock;
    bool closed;
    /* Of a listener: for what it accepts, and the socket file it made. */
    int timeout;
    char *path;
    ino_t inode;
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

/* Removes the socket file of a Unix listener, unless another took its place. */
static void unlink_socket(Connection *c) {
    struct stat info;
    if (c->path && !lstat(c->path, &info) && S_ISSOCK(info.st_mode) && info.st_ino == c->inode) unlink(c->path);
}

/* Runs when the last reference goes, so no other task can be using it. */
static void release_connection(Handle *h) {
    Connection *c = (Connection *)h;
    if (c->tls) {
        ssl.shutdown(c->tls);
        ssl.free(c->tls);
    }
    if (!c->closed) unlink_socket(c);
    free(c->path);
    if (h->descriptor >= 0) close((int)h->descriptor);
    pthread_mutex_destroy(&c->lock);
}

static void limit_waits(int s, int timeout) {
    struct timeval limit = { timeout / 1000, (timeout % 1000) * 1000 };
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof limit);
    setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &limit, sizeof limit);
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
    limit_waits(s, timeout);
    return s;
}

/* Why a host, port or timeout cannot be used, or null. */
static const char *unusable(Val host, int64_t port, int64_t lowest, int64_t timeout) {
    const Text *name = PTR(Text, host);
    if (ray_cancelled()) return "cancelled: another task failed";
    if (strlen(name->data) != (size_t)name->len) return "invalid host";
    if (port < lowest || port > 65535) return lowest ? "the port must be between 1 and 65535" : "the port must be between 0 and 65535";
    if (timeout < 1 || timeout > 3600000) return "the timeout must be between 1 and 3600000";
    return 0;
}

static bool host_allowed(Val host, const char *const *hosts, int64_t count) {
    bool allowed = !count;
    for (int64_t i = 0; i < count && !allowed; i++) allowed = !strcasecmp(PTR(Text, host)->data, hosts[i]);
    return allowed;
}

/* The socket, or -1 with `*error` set. `hosts` limits where it may go. */
static int open_socket(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    const Text *name = PTR(Text, host);
    const char *why = unusable(host, port, 1, timeout);
    if (!why && !host_allowed(host, hosts, count)) why = "host not allowed by `uses network(...)`";
    if (why) return ray_error(why, error), -1;
    char service[16];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM }, *found;
    int code = getaddrinfo(name->data, service, &hints, &found);
    if (code) return ray_error(gai_strerror(code), error), -1;
    int s = -1;
    for (struct addrinfo *a = found; a && s < 0; a = a->ai_next) s = connect_within(a, (int)timeout);
    int failed = errno;
    freeaddrinfo(found);
    if (s < 0) ray_error(strerror(failed), error);
    return s;
}

static Val wrap(int socket, void *tls) {
    Connection *c = ray_alloc(sizeof *c);
    *c = (Connection){ .handle = { 1, release_connection, socket }, .tls = tls };
    pthread_mutex_init(&c->lock, 0);
    return VAL(c);
}

/* What a client certificate and a certificate authority of one's own need. */
static struct {
    void *(*buffer)(const void *, int);
    int (*buffer_free)(void *);
    void *(*read_certificate)(void *, void *, int (*)(char *, int, int, void *), void *);
    void *(*read_key)(void *, void *, int (*)(char *, int, int, void *), void *);
    void (*certificate_free)(void *);
    void (*key_free)(void *);
    void *(*store)(const void *);
    int (*trust)(void *, void *);
    int (*use_certificate)(void *, void *);
    int (*use_key)(void *, void *);
    int (*check)(const void *);
    void (*context_free)(void *);
    void (*clear_errors)(void);
    bool loaded;
} pem;

static pthread_once_t pem_once = PTHREAD_ONCE_INIT;

static void load_pem(void) {
    void *lib = dlopen("libssl.so.3", RTLD_NOW); /* finds libcrypto's too */
    if (!lib) return;
    *(void **)&pem.buffer = dlsym(lib, "BIO_new_mem_buf");
    *(void **)&pem.buffer_free = dlsym(lib, "BIO_free");
    *(void **)&pem.read_certificate = dlsym(lib, "PEM_read_bio_X509");
    *(void **)&pem.read_key = dlsym(lib, "PEM_read_bio_PrivateKey");
    *(void **)&pem.certificate_free = dlsym(lib, "X509_free");
    *(void **)&pem.key_free = dlsym(lib, "EVP_PKEY_free");
    *(void **)&pem.store = dlsym(lib, "SSL_CTX_get_cert_store");
    *(void **)&pem.trust = dlsym(lib, "X509_STORE_add_cert");
    *(void **)&pem.use_certificate = dlsym(lib, "SSL_CTX_use_certificate");
    *(void **)&pem.use_key = dlsym(lib, "SSL_CTX_use_PrivateKey");
    *(void **)&pem.check = dlsym(lib, "SSL_CTX_check_private_key");
    *(void **)&pem.context_free = dlsym(lib, "SSL_CTX_free");
    *(void **)&pem.clear_errors = dlsym(lib, "ERR_clear_error");
    pem.loaded = pem.buffer && pem.buffer_free && pem.read_certificate && pem.read_key && pem.certificate_free &&
                 pem.key_free && pem.store && pem.trust && pem.use_certificate && pem.use_key && pem.check &&
                 pem.context_free && pem.clear_errors;
}

/* Never ask a terminal for the password of an encrypted key. */
static int no_password(char *to, int size, int writing, void *data) {
    (void)to, (void)size, (void)writing, (void)data;
    return 0;
}

static bool trust_authority(void *target, const Text *text) {
    void *from = pem.buffer(text->data, (int)text->len), *certificate;
    int added = 0;
    bool ok = from != 0;
    while (ok && (certificate = pem.read_certificate(from, 0, no_password, 0))) {
        ok = pem.trust(pem.store(target), certificate) == 1;
        pem.certificate_free(certificate);
        added++;
    }
    if (from) pem.buffer_free(from);
    return ok && added;
}

/* The client's certificate, the chain that may follow it, and its key. */
static bool present(void *target, const Text *chain, const Text *key) {
    void *from = pem.buffer(chain->data, (int)chain->len);
    void *certificate = from ? pem.read_certificate(from, 0, no_password, 0) : 0;
    bool ok = certificate && pem.use_certificate(target, certificate) == 1;
    if (certificate) pem.certificate_free(certificate);
    while (ok && (certificate = pem.read_certificate(from, 0, no_password, 0))) {
        ok = ssl.context_set(target, 89 /* SSL_CTRL_CHAIN_CERT */, 1 /* copy */, certificate) == 1;
        pem.certificate_free(certificate);
    }
    if (from) pem.buffer_free(from);
    from = ok ? pem.buffer(key->data, (int)key->len) : 0;
    void *parsed = from ? pem.read_key(from, 0, no_password, 0) : 0;
    ok = parsed && pem.use_key(target, parsed) == 1 && pem.check(target) == 1;
    if (parsed) pem.key_free(parsed);
    if (from) pem.buffer_free(from);
    return ok;
}

void ray_tls_context_free(void *own) {
    pthread_once(&pem_once, load_pem);
    if (own && pem.loaded) pem.context_free(own);
}

/* A client context that trusts only `authority`, when it is not empty, in place
 * of the system's, and presents `certificate` with `key`, all PEM texts. Null
 * with `*why` set when they cannot be used. */
void *ray_tls_context(const Text *authority, const Text *certificate, const Text *key, const char **why) {
    pthread_once(&once, load);
    pthread_once(&pem_once, load_pem);
    if (!context || !pem.loaded) return *why = "could not load libssl.so.3", (void *)0;
    if (!certificate->len != !key->len) return *why = "a client certificate and its key go together", (void *)0;
    void *own = ssl.context(ssl.method());
    if (!own) return *why = "could not set up TLS", (void *)0;
    ssl.verify(own, 1 /* SSL_VERIFY_PEER */, 0);
    ssl.context_set(own, 123 /* minimum protocol */, 0x0303 /* TLS 1.2 */, 0);
    const char *refused = 0;
    if (!authority->len) ssl.default_paths(own);
    else if (!trust_authority(own, authority)) refused = "could not read the certificate authority";
    if (!refused && certificate->len && !present(own, certificate, key))
        refused = "could not read the client certificate, or the key is not its own";
    pem.clear_errors(); /* reading past the last certificate leaves one */
    if (!refused) return own;
    pem.context_free(own);
    return *why = refused, (void *)0;
}

/* A TLS session over an open socket whose certificate is for `name`, or 0.
 * `own` is a context of `ray_tls_context`, or null for the system's. */
void *ray_tls_client_in(void *own, int s, const char *name) {
    pthread_once(&once, load);
    if (!context) return 0;
    void *session = ssl.session(own ? own : context);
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

void *ray_tls_client(int s, const char *name) { return ray_tls_client_in(0, s, name); }

/* A connected socket to an allowed host, or -1 with `*error` set. */
int ray_dial(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    return open_socket(host, port, timeout, hosts, count, error);
}

Val ray_network_connect(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    ray_refuse_unfaked(PTR(Text, host)->data);
    int s = open_socket(host, port, timeout, hosts, count, error);
    return s < 0 ? 0 : wrap(s, 0);
}

Val ray_network_secure(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    pthread_once(&once, load);
    if (!context) return ray_error("could not load libssl.so.3", error);
    int s = open_socket(host, port, timeout, hosts, count, error);
    if (s < 0) return 0;
    const char *name = PTR(Text, host)->data;
    void *session = ray_tls_client(s, name);
    if (!session) {
        close(s);
        return ray_error("the TLS handshake failed: check the certificate and the host name", error);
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
        if (ray_cancelled()) return "cancelled: another task failed";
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

/* Bytes OpenSSL already took from the socket do not show in `poll`. */
static bool buffered(Connection *c) {
    if (!c->tls) return false;
    pthread_mutex_lock(&c->lock);
    int pending = ssl.pending(c->tls);
    pthread_mutex_unlock(&c->lock);
    return pending > 0;
}

/* The indices of the connections with something to receive, which includes a
 * closed other side; none when the time ran out. */
Val ray_network_wait(Val connections, int64_t timeout, Val *error) {
    const List *list = PTR(List, connections);
    if (timeout < 0 || timeout > INT32_MAX) return ray_error("the timeout must be from 0 to 2147483647", error);
    struct pollfd *watched = malloc((size_t)(list->len ? list->len : 1) * sizeof *watched);
    if (!watched) ray_panic("out of memory", "");
    struct timespec start, now;
    clock_gettime(CLOCK_MONOTONIC, &start);
    const char *why = 0;
    int ready = 0;
    bool waiting = false;
    for (int64_t left = timeout; !why;) {
        for (int64_t i = 0; i < list->len; i++) {
            Connection *c = PTR(Connection, list->items[i]);
            watched[i] = (struct pollfd){ (int)c->handle.descriptor, POLLIN, 0 };
            if (closed(c)) why = "the connection is closed";
            else if (buffered(c)) waiting = true;
        }
        if (ray_cancelled()) why = "cancelled: another task failed";
        if (why) break;
        ready = poll(watched, (nfds_t)list->len, waiting ? 0 : (int)(left < 50 ? left : 50));
        if (ready < 0 && errno != EINTR) why = strerror(errno);
        if (ready > 0 || waiting) break;
        clock_gettime(CLOCK_MONOTONIC, &now);
        left = timeout - (now.tv_sec - start.tv_sec) * 1000 - (now.tv_nsec - start.tv_nsec) / 1000000;
        if (left <= 0) break;
    }
    Val found = 0;
    if (!why) {
        found = ray_list_new(0);
        for (int64_t i = 0; i < list->len; i++)
            if ((ready > 0 && watched[i].revents) || buffered(PTR(Connection, list->items[i])))
                ray_list_push(found, i);
    }
    free(watched);
    return why ? ray_error(why, error) : found;
}

Val ray_network_send(Val connection, Val data, Val *error) {
    Connection *c = PTR(Connection, connection);
    if (closed(c)) return ray_error("the connection is closed", error);
    const char *at = ray_data(PTR(Text, data));
    size_t left = (size_t)PTR(Text, data)->len;
    while (left) {
        if (ray_cancelled()) return ray_error("cancelled: another task failed", error);
        ssize_t sent;
        if (c->tls) {
            pthread_mutex_lock(&c->lock);
            sent = ssl.write(c->tls, at, left > (1 << 20) ? 1 << 20 : (int)left);
            pthread_mutex_unlock(&c->lock);
        } else {
            sent = send((int)c->handle.descriptor, at, left, MSG_NOSIGNAL);
        }
        if (sent <= 0) return ray_error("could not send", error);
        at += sent;
        left -= (size_t)sent;
    }
    return 0;
}

Val ray_network_receive(Val connection, int64_t limit, Val *error) {
    Connection *c = PTR(Connection, connection);
    if (limit < 1 || limit > RECEIVE_LIMIT) return ray_error("the limit must be between 1 and 16 MiB", error);
    const char *why = await(c);
    if (why) return ray_error(why, error);
    char *data = ray_alloc((size_t)limit);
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
        ray_free(data);
        return ray_error(why, error);
    }
    Val out = ray_text(data, n);
    ray_free(data);
    return out;
}

/* For descriptor passing (shared.c): the descriptor of an open Unix socket that
 * has something to read, if `reading`; -1 with `*why` set. */
int ray_network_unix(Val connection, bool reading, const char **why) {
    Connection *c = PTR(Connection, connection);
    int family = 0;
    socklen_t size = sizeof family;
    if (closed(c)) *why = "the connection is closed";
    else if (getsockopt((int)c->handle.descriptor, SOL_SOCKET, SO_DOMAIN, &family, &size) || family != AF_UNIX)
        *why = "descriptors only pass over a Unix socket";
    else if (!reading || !(*why = await(c))) return (int)c->handle.descriptor;
    return -1;
}

Val ray_network_close(Val connection) {
    /* `network.close` is one symbol for every type of `network`. */
    if (ray_descriptor_close(connection)) return 0;
    Connection *c = PTR(Connection, connection);
    /* Wakes a task that is waiting to receive on it. */
    if (!__atomic_exchange_n(&c->closed, true, __ATOMIC_SEQ_CST)) {
        unlink_socket(c);
        shutdown((int)c->handle.descriptor, SHUT_RDWR);
    }
    return 0;
}

/* TCP and Unix listeners. They do not block, so that `accept` can be
 * interrupted and several tasks can wait on one. */
static Val listening(int s, int64_t timeout) {
    fcntl(s, F_SETFL, fcntl(s, F_GETFL) | O_NONBLOCK);
    Val out = wrap(s, 0);
    PTR(Connection, out)->timeout = (int)timeout;
    return out;
}

/* A socket bound to a local address, or -1 with `*error` set. */
static int bound(Val address, int64_t port, int64_t timeout, int type, Val *error) {
    const char *why = unusable(address, port, 0, timeout);
    if (why) return ray_error(why, error), -1;
    char service[16];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = type, .ai_flags = AI_PASSIVE }, *found;
    int code = getaddrinfo(PTR(Text, address)->data, service, &hints, &found);
    if (code) return ray_error(gai_strerror(code), error), -1;
    int s = -1, failed = 0;
    for (struct addrinfo *a = found; a && s < 0; a = a->ai_next) {
        s = socket(a->ai_family, a->ai_socktype | SOCK_CLOEXEC, a->ai_protocol);
        if (s < 0) {
            failed = errno;
            continue;
        }
        int yes = 1;
        /* A server that restarts takes its port back. */
        if (type == SOCK_STREAM) setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
        if (bind(s, a->ai_addr, a->ai_addrlen) || (type == SOCK_STREAM && listen(s, 128))) {
            failed = errno;
            close(s);
            s = -1;
        }
    }
    freeaddrinfo(found);
    if (s < 0) ray_error(strerror(failed), error);
    return s;
}

Val ray_network_listen(Val address, int64_t port, int64_t timeout, Val *error) {
    int s = bound(address, port, timeout, SOCK_STREAM, error);
    return s < 0 ? 0 : listening(s, timeout);
}

/* The address of a Unix socket; why it cannot be used, or null. `hosts` holds
 * `unix:path` for each path that `uses network(...)` allows. */
static const char *unix_address(Val path, int64_t timeout, const char *const *hosts, int64_t count,
                                struct sockaddr_un *to) {
    const Text *name = PTR(Text, path);
    if (ray_cancelled()) return "cancelled: another task failed";
    if (!name->len || (size_t)name->len >= sizeof to->sun_path || strlen(name->data) != (size_t)name->len)
        return "the path of a socket has between 1 and 107 bytes";
    if (timeout < 1 || timeout > 3600000) return "the timeout must be between 1 and 3600000";
    bool allowed = !count;
    for (int64_t i = 0; i < count && !allowed; i++)
        allowed = !strncmp(hosts[i], "unix:", 5) && !strcmp(hosts[i] + 5, name->data);
    if (!allowed) return "path not allowed by `uses network(...)`";
    *to = (struct sockaddr_un){ .sun_family = AF_UNIX };
    memcpy(to->sun_path, name->data, (size_t)name->len);
    return 0;
}

static int connect_unix(struct sockaddr_un *to, int timeout) {
    struct addrinfo a = { .ai_family = AF_UNIX, .ai_socktype = SOCK_STREAM,
                          .ai_addr = (struct sockaddr *)to, .ai_addrlen = sizeof *to };
    return connect_within(&a, timeout);
}

Val ray_network_connectUnix(Val path, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    ray_refuse_unfaked(PTR(Text, path)->data);
    struct sockaddr_un to;
    const char *why = unix_address(path, timeout, hosts, count, &to);
    if (why) return ray_error(why, error);
    int s = connect_unix(&to, (int)timeout);
    return s < 0 ? ray_error(strerror(errno), error) : wrap(s, 0);
}

Val ray_network_listenUnix(Val path, int64_t timeout, const char *const *hosts, int64_t count, Val *error) {
    struct sockaddr_un to;
    const char *why = unix_address(path, timeout, hosts, count, &to);
    if (why) return ray_error(why, error);
    int s = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (s < 0) return ray_error(strerror(errno), error);
    int failed = bind(s, (struct sockaddr *)&to, sizeof to) ? errno : 0;
    struct stat info;
    /* A file that a server left behind refuses connections; nothing else is
     * removed. */
    if (failed == EADDRINUSE && !lstat(to.sun_path, &info) && S_ISSOCK(info.st_mode)) {
        int other = connect_unix(&to, (int)timeout);
        if (other >= 0) close(other);
        else if (errno == ECONNREFUSED && !unlink(to.sun_path))
            failed = bind(s, (struct sockaddr *)&to, sizeof to) ? errno : 0;
    }
    if (!failed && (listen(s, 128) || lstat(to.sun_path, &info))) failed = errno;
    if (failed) {
        close(s);
        return ray_error(strerror(failed), error);
    }
    Val out = listening(s, timeout);
    Connection *c = PTR(Connection, out);
    c->path = strdup(to.sun_path);
    c->inode = info.st_ino;
    return out;
}

Val ray_network_accept(Val listener, Val *error) {
    Connection *c = PTR(Connection, listener);
    for (;;) {
        if (closed(c)) return ray_error("the listener is closed", error);
        if (ray_cancelled()) return ray_error("cancelled: another task failed", error);
        struct pollfd ready = { (int)c->handle.descriptor, POLLIN, 0 };
        if (poll(&ready, 1, 50) == 0) continue;
        int s = accept4((int)c->handle.descriptor, 0, 0, SOCK_CLOEXEC);
        if (s >= 0) {
            limit_waits(s, c->timeout);
            return wrap(s, 0);
        }
        if (!closed(c) && errno != EAGAIN && errno != EINTR && errno != ECONNABORTED)
            return ray_error(strerror(errno), error);
    }
}

/* The local port of a listener or a datagram socket; 0 for a Unix one. */
int64_t ray_network_port(Val socket) {
    struct sockaddr_storage at = {0};
    socklen_t size = sizeof at;
    if (getsockname((int)PTR(Connection, socket)->handle.descriptor, (struct sockaddr *)&at, &size)) return 0;
    if (at.ss_family == AF_INET) return ntohs(((struct sockaddr_in *)&at)->sin_port);
    if (at.ss_family == AF_INET6) return ntohs(((struct sockaddr_in6 *)&at)->sin6_port);
    return 0;
}

/* One socket for both families, where the system has IPv6. */
Val ray_network_udp(int64_t timeout, Val *error) {
    if (timeout < 1 || timeout > 3600000) return ray_error("the timeout must be between 1 and 3600000", error);
    int s = socket(AF_INET6, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    int no = 0;
    if (s >= 0) setsockopt(s, IPPROTO_IPV6, IPV6_V6ONLY, &no, sizeof no);
    else s = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    if (s < 0) return ray_error(strerror(errno), error);
    limit_waits(s, (int)timeout);
    return wrap(s, 0);
}

Val ray_network_udpBind(Val address, int64_t port, int64_t timeout, Val *error) {
    int s = bound(address, port, timeout, SOCK_DGRAM, error);
    if (s < 0) return 0;
    limit_waits(s, (int)timeout);
    return wrap(s, 0);
}

Val ray_network_sendTo(Val socket, Val data, Val host, int64_t port, const char *const *hosts, int64_t count, Val *error) {
    Connection *c = PTR(Connection, socket);
    ray_refuse_unfaked(PTR(Text, host)->data);
    if (closed(c)) return ray_error("the socket is closed", error);
    const char *why = unusable(host, port, 1, 1);
    if (!why && !host_allowed(host, hosts, count)) why = "host not allowed by `uses network(...)`";
    if (why) return ray_error(why, error);
    int fd = (int)c->handle.descriptor, family = AF_INET;
    socklen_t size = sizeof family;
    getsockopt(fd, SOL_SOCKET, SO_DOMAIN, &family, &size);
    char service[16];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_DGRAM }, *found, *chosen = 0;
    int code = getaddrinfo(PTR(Text, host)->data, service, &hints, &found);
    if (code) return ray_error(gai_strerror(code), error);
    /* Nothing says whether a datagram arrived, so one address has to do: IPv4
     * when the name has one. */
    for (struct addrinfo *a = found; a; a = a->ai_next) {
        if (a->ai_family == AF_INET) {
            chosen = a;
            break;
        }
        if (!chosen && a->ai_family == family) chosen = a;
    }
    ssize_t sent = -1;
    errno = EAFNOSUPPORT;
    if (chosen && chosen->ai_family == AF_INET && family == AF_INET6) {
        const struct sockaddr_in *from = (const struct sockaddr_in *)chosen->ai_addr;
        struct sockaddr_in6 to = { .sin6_family = AF_INET6, .sin6_port = from->sin_port };
        to.sin6_addr.s6_addr[10] = to.sin6_addr.s6_addr[11] = 0xFF;
        memcpy(&to.sin6_addr.s6_addr[12], &from->sin_addr, 4);
        sent = sendto(fd, ray_data(PTR(Text, data)), (size_t)PTR(Text, data)->len, MSG_NOSIGNAL, (struct sockaddr *)&to, sizeof to);
    } else if (chosen) {
        sent = sendto(fd, ray_data(PTR(Text, data)), (size_t)PTR(Text, data)->len, MSG_NOSIGNAL, chosen->ai_addr, chosen->ai_addrlen);
    }
    int failed = errno;
    freeaddrinfo(found);
    return sent < 0 ? ray_error(strerror(failed), error) : 0;
}

/* `Datagram { data, host, port }` */
Val ray_network_receiveFrom(Val socket, int64_t limit, Val *error) {
    Connection *c = PTR(Connection, socket);
    if (limit < 1 || limit > 65535) return ray_error("the limit must be between 1 and 65535", error);
    struct sockaddr_storage from;
    socklen_t size;
    char data[65535];
    ssize_t n;
    do {
        const char *why = await(c);
        if (why) return ray_error(why, error);
        size = sizeof from;
        /* Another task may have taken it; `MSG_TRUNC` gives the whole length. */
        n = recvfrom((int)c->handle.descriptor, data, (size_t)limit, MSG_DONTWAIT | MSG_TRUNC, (struct sockaddr *)&from, &size);
    } while (n < 0 && errno == EAGAIN && !closed(c));
    if (closed(c)) return ray_error("the socket is closed", error);
    if (n < 0) return ray_error("could not receive", error);
    if (n > limit) return ray_error("the datagram is larger than the limit", error);
    char host[256], service[16];
    if (getnameinfo((struct sockaddr *)&from, size, host, sizeof host, service, sizeof service, NI_NUMERICHOST | NI_NUMERICSERV))
        return ray_error("could not read the address of the sender", error);
    const char *name = strncmp(host, "::ffff:", 7) || !strchr(host + 7, '.') ? host : host + 7;
    Val out = ray_record(3);
    PTR(Record, out)->fields[0] = ray_text(data, n);
    PTR(Record, out)->fields[1] = ray_cstring(name);
    PTR(Record, out)->fields[2] = atoi(service);
    return out;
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

void *ray_tls_server(const char *certificate, const char *key, const char **why) {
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
void *ray_tls_accept(void *server, int socket) {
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

int ray_tls_read(void *session, void *to, int n) { return ssl.read(session, to, n); }
int ray_tls_write(void *session, const void *from, int n) { return ssl.write(session, from, n); }
int ray_tls_pending(void *session) { return ssl.pending(session); }
void ray_tls_close(void *session) {
    ssl.shutdown(session);
    ssl.free(session);
}
