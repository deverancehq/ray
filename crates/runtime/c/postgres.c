/* The `postgres` library: the version 3 protocol over TCP, with TLS when asked
 * and SCRAM-SHA-256 passwords. What the server sends is bounded and checked. */
#include <ctype.h>
#include <dlfcn.h>
#include <errno.h>
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include "database.h"
#include "http.h"

#define MESSAGE_LIMIT (64u << 20)
#define POOL_MAXIMUM 1000

typedef struct {
    Handle handle;
    int socket;
    void *tls;
    bool broken;
    char status; /* of the last ReadyForQuery: idle, in a transaction or failed */
    Val pool;    /* where it goes back to, or 0 */
    pthread_mutex_t lock;
} Connection;

/* How to open a connection. */
typedef struct {
    Val host;
    int64_t port, timeout;
    char *database, *user, *password;
    bool secure;
    void *tls; /* a context of its own, or null */
} Settings;

typedef struct { int socket; void *tls; } Idle;

typedef struct {
    Handle handle;
    pthread_mutex_t lock;
    pthread_cond_t returned;
    Settings settings;
    int64_t size, open, free; /* the most, the connections there are, and those idle */
    Idle *idle;
} Pool;

static const RayType pool_type = { K_HANDLE, "Pool", 0, 0, 0, 0 };

static struct {
    unsigned char *(*sha256)(const unsigned char *, size_t, unsigned char *);
    const void *(*digest)(void);
    unsigned char *(*hmac)(const void *, const void *, int, const unsigned char *, size_t, unsigned char *, unsigned *);
    int (*pbkdf2)(const char *, int, const unsigned char *, int, int, const void *, int, unsigned char *);
    int (*same)(const void *, const void *, size_t);
} crypto;

static bool loaded;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libcrypto.so.3", RTLD_NOW);
    if (!lib) return;
    *(void **)&crypto.sha256 = dlsym(lib, "SHA256");
    *(void **)&crypto.digest = dlsym(lib, "EVP_sha256");
    *(void **)&crypto.hmac = dlsym(lib, "HMAC");
    *(void **)&crypto.pbkdf2 = dlsym(lib, "PKCS5_PBKDF2_HMAC");
    *(void **)&crypto.same = dlsym(lib, "CRYPTO_memcmp");
    loaded = crypto.sha256 && crypto.digest && crypto.hmac && crypto.pbkdf2 && crypto.same;
}

static bool write_all(Connection *c, const char *data, size_t n) {
    while (n) {
        ssize_t sent = c->tls ? ray_tls_write(c->tls, data, (int)(n < 1 << 20 ? n : 1 << 20))
                              : send(c->socket, data, n, MSG_NOSIGNAL);
        if (sent <= 0) return false;
        data += sent;
        n -= (size_t)sent;
    }
    return true;
}

static bool read_all(Connection *c, char *to, size_t n) {
    while (n) {
        ssize_t got = c->tls ? ray_tls_read(c->tls, to, (int)(n < 1 << 20 ? n : 1 << 20)) : recv(c->socket, to, n, 0);
        if (got <= 0) return false;
        to += got;
        n -= (size_t)got;
    }
    return true;
}

static void put32(Buffer *b, int64_t v) {
    char out[4] = { (char)(v >> 24), (char)(v >> 16), (char)(v >> 8), (char)v };
    ray_buffer_add(b, out, 4);
}

static void put16(Buffer *b, int v) {
    char out[2] = { (char)(v >> 8), (char)v };
    ray_buffer_add(b, out, 2);
}

static void put_string(Buffer *b, const char *s) { ray_buffer_add(b, s, strlen(s) + 1); }

/* Opens a message of `type`; `finish` writes its length. */
static size_t begin(Buffer *b, char type) {
    ray_buffer_add(b, &type, 1);
    size_t at = b->len;
    put32(b, 0);
    return at;
}

static void finish(Buffer *b, size_t at) {
    size_t n = b->len - at;
    for (int i = 0; i < 4; i++) b->data[at + i] = (char)(n >> (24 - 8 * i));
}

static int32_t get32(const char *p) {
    const unsigned char *u = (const unsigned char *)p;
    return (int32_t)((uint32_t)u[0] << 24 | (uint32_t)u[1] << 16 | (uint32_t)u[2] << 8 | u[3]);
}

static int get16(const char *p) {
    const unsigned char *u = (const unsigned char *)p;
    return (int16_t)(u[0] << 8 | u[1]);
}

/* The next message: its type, or 0 if the connection failed. The body is
 * NUL-terminated past its end and must be freed. */
static char next(Connection *c, char **body, size_t *length) {
    char head[5];
    *body = 0;
    if (!read_all(c, head, 5)) return 0;
    uint32_t n = (uint32_t)get32(head + 1);
    if (n < 4 || n > MESSAGE_LIMIT) return 0;
    *length = n - 4;
    *body = ray_alloc(*length + 1);
    if (!read_all(c, *body, *length)) return ray_free(*body), *body = 0, (char)0;
    if (head[0] == 'Z') c->status = *length ? (*body)[0] : 0;
    return head[0];
}

/* The message of an ErrorResponse. */
static void server_error(const char *body, size_t n, char *why, size_t room) {
    for (size_t i = 0; i < n && body[i];) {
        char field = body[i++];
        if (field == 'M') snprintf(why, room, "%s", body + i);
        i += strlen(body + i) + 1;
    }
}

static const char alphabet[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

static void base64(const unsigned char *in, size_t n, char *out) {
    size_t o = 0;
    for (size_t i = 0; i < n; i += 3) {
        uint32_t v = (uint32_t)in[i] << 16 | (i + 1 < n ? (uint32_t)in[i + 1] << 8 : 0) | (i + 2 < n ? in[i + 2] : 0);
        out[o++] = alphabet[v >> 18];
        out[o++] = alphabet[v >> 12 & 63];
        out[o++] = i + 1 < n ? alphabet[v >> 6 & 63] : '=';
        out[o++] = i + 2 < n ? alphabet[v & 63] : '=';
    }
    out[o] = 0;
}

static int unbase64(const char *in, unsigned char *out, size_t room) {
    uint32_t v = 0;
    int bits = 0;
    size_t n = 0;
    for (; *in && *in != '='; in++) {
        const char *at = strchr(alphabet, *in);
        if (!at) return -1;
        v = v << 6 | (uint32_t)(at - alphabet);
        if ((bits += 6) >= 8) {
            bits -= 8;
            if (n == room) return -1;
            out[n++] = (unsigned char)(v >> bits);
        }
    }
    return (int)n;
}

static void mac(const unsigned char *key, const char *data, unsigned char *out) {
    unsigned n = 0;
    crypto.hmac(crypto.digest(), key, 32, (const unsigned char *)data, strlen(data), out, &n);
}

/* The value after `name=` in a SCRAM message, up to the next comma. */
static bool attribute(const char *message, char name, char *out, size_t room) {
    for (const char *p = message; p && *p; p = strchr(p, ','), p = p ? p + 1 : 0) {
        if (p[0] == name && p[1] == '=') {
            size_t n = strcspn(p + 2, ",");
            if (n >= room) return false;
            memcpy(out, p + 2, n);
            out[n] = 0;
            return true;
        }
    }
    return false;
}

/* RFC 5802 and 7677. The server has to prove it knows the password too. */
static bool scram(Connection *c, const char *password, char *why, size_t room) {
    unsigned char random[18];
    if (getrandom(random, sizeof random, 0) != sizeof random) return snprintf(why, room, "no randomness"), false;
    char nonce[32];
    base64(random, sizeof random, nonce);
    char first[64];
    snprintf(first, sizeof first, "n=,r=%s", nonce);
    Buffer out = {0};
    size_t at = begin(&out, 'p');
    put_string(&out, "SCRAM-SHA-256");
    put32(&out, (int64_t)strlen(first) + 3);
    ray_buffer_str(&out, "n,,");
    ray_buffer_str(&out, first);
    finish(&out, at);
    bool sent = write_all(c, out.data, out.len);
    out.len = 0;

    char *body = 0;
    size_t n = 0;
    char type = sent ? next(c, &body, &n) : 0;
    char combined[256], salt_text[256], rounds_text[16];
    unsigned char salt[128], salted[32], client_key[32], stored[32], signature[32], proof[32], server_key[32];
    int salt_length = 0, rounds = 0;
    bool ok = type == 'R' && n > 4 && get32(body) == 11 && attribute(body + 4, 'r', combined, sizeof combined) &&
              attribute(body + 4, 's', salt_text, sizeof salt_text) && attribute(body + 4, 'i', rounds_text, sizeof rounds_text) &&
              !strncmp(combined, nonce, strlen(nonce)) && (salt_length = unbase64(salt_text, salt, sizeof salt)) > 0 &&
              (rounds = atoi(rounds_text)) > 0 && rounds <= 1000000;
    char auth[1024], proof_text[64], signed_text[64];
    if (ok) {
        snprintf(auth, sizeof auth, "%s,%s,c=biws,r=%s", first, body + 4, combined);
        ok = crypto.pbkdf2(password, (int)strlen(password), salt, salt_length, rounds, crypto.digest(), 32, salted) == 1;
    } else if (type == 'E') {
        server_error(body, n, why, room);
    }
    ray_free(body);
    if (!ok) return why[0] || snprintf(why, room, "the server's authentication was not understood"), false;

    mac(salted, "Client Key", client_key);
    crypto.sha256(client_key, 32, stored);
    mac(stored, auth, signature);
    for (int i = 0; i < 32; i++) proof[i] = client_key[i] ^ signature[i];
    base64(proof, 32, proof_text);
    char final[400];
    snprintf(final, sizeof final, "c=biws,r=%s,p=%s", combined, proof_text);
    at = begin(&out, 'p');
    ray_buffer_str(&out, final);
    finish(&out, at);
    sent = write_all(c, out.data, out.len);
    ray_free(out.data);

    type = sent ? next(c, &body, &n) : 0;
    mac(salted, "Server Key", server_key);
    mac(server_key, auth, signature);
    base64(signature, 32, signed_text);
    char theirs[64];
    ok = type == 'R' && n > 4 && get32(body) == 12 && attribute(body + 4, 'v', theirs, sizeof theirs) &&
         strlen(theirs) == strlen(signed_text) && !crypto.same(theirs, signed_text, strlen(theirs));
    if (!ok && type == 'E') server_error(body, n, why, room);
    ray_free(body);
    if (!ok && !why[0]) snprintf(why, room, "the server could not prove it knows the password");
    return ok;
}

/* Startup, authentication and everything up to the first ReadyForQuery. */
static bool start(Connection *c, const char *user, const char *database, const char *password, char *why, size_t room) {
    Buffer out = {0};
    put32(&out, 0);
    put32(&out, 196608); /* protocol 3.0 */
    put_string(&out, "user");
    put_string(&out, user);
    put_string(&out, "database");
    put_string(&out, database);
    put_string(&out, "client_encoding");
    put_string(&out, "UTF8");
    put_string(&out, "");
    finish(&out, 0);
    bool sent = write_all(c, out.data, out.len);
    ray_free(out.data);
    bool authenticated = false;
    while (sent) {
        char *body;
        size_t n;
        char type = next(c, &body, &n);
        if (!type) break;
        if (type == 'E') {
            server_error(body, n, why, room);
            ray_free(body);
            return false;
        }
        if (type == 'R' && n >= 4) {
            int32_t method = get32(body);
            if (method == 10) authenticated = scram(c, password, why, room);
            else if (method == 0 && authenticated) { /* proven by SCRAM */ }
            else if (method == 0 && !*password) authenticated = true; /* none was given, none is asked */
            else if (method == 0) snprintf(why, room, "the server did not ask for the password, so it cannot be trusted: give an empty one to connect anyway");
            else snprintf(why, room, "only SCRAM-SHA-256 authentication is supported");
            if (why[0]) {
                ray_free(body);
                return false;
            }
        }
        ray_free(body);
        if (type == 'Z') return authenticated;
    }
    if (!why[0]) snprintf(why, room, "the server closed the connection");
    return false;
}

static void goodbye(Connection *c) {
    if (!c->broken) write_all(c, "X\0\0\0\4", 5);
    if (c->tls) ray_tls_close(c->tls);
    close(c->socket);
}

/* Undoes what a borrower left: `set`, temporary tables, prepared statements
 * and locks. False when the connection is not fit to be lent again. */
static bool reset(Connection *c) {
    if (c->broken || c->status != 'I') return false; /* closing rolls back */
    static const char discard[] = "Q\0\0\0\20DISCARD ALL";
    if (!write_all(c, discard, sizeof discard)) return false;
    bool clean = true;
    for (;;) {
        char *body;
        size_t n;
        char type = next(c, &body, &n);
        ray_free(body);
        if (!type) return false;
        if (type == 'E') clean = false;
        if (type == 'Z') return clean && c->status == 'I';
    }
}

static void destroy(Handle *h) {
    Connection *c = (Connection *)h;
    pthread_mutex_destroy(&c->lock);
    if (!c->pool) {
        goodbye(c);
        return;
    }
    Pool *pool = PTR(Pool, c->pool);
    bool kept = reset(c);
    if (!kept) goodbye(c);
    pthread_mutex_lock(&pool->lock);
    if (kept) pool->idle[pool->free++] = (Idle){ c->socket, c->tls };
    else pool->open--;
    pthread_cond_signal(&pool->returned);
    pthread_mutex_unlock(&pool->lock);
    ray_release(c->pool, &pool_type);
}

static void forget(Settings *s) {
    static const RayType text_type = { K_TEXT, "Text", 0, 0, 0, 0 };
    ray_release(s->host, &text_type);
    free(s->database);
    free(s->user);
    free(s->password);
    ray_tls_context_free(s->tls);
}

/* False with `why` filled when the settings cannot be used. */
static bool settle(Settings *s, Val host, int64_t port, Val database, Val user, Val password, int64_t secure,
                   int64_t timeout, Val authority, Val certificate, Val key, const char **why) {
    pthread_once(&once, load);
    if (!loaded) return *why = "could not load libcrypto.so.3", false;
    void *tls = 0;
    if (PTR(Text, authority)->len || PTR(Text, certificate)->len || PTR(Text, key)->len) {
        /* Never send in the clear what was meant to be encrypted. */
        if (!secure) return *why = "certificates need `secure: true`", false;
        tls = ray_tls_context(PTR(Text, authority), PTR(Text, certificate), PTR(Text, key), why);
        if (!tls) return false;
    }
    ray_retain(host);
    *s = (Settings){ host, port, timeout, strdup(PTR(Text, database)->data), strdup(PTR(Text, user)->data),
                     strdup(PTR(Text, password)->data), secure, tls };
    return true;
}

/* A connection that is ready for statements, or null with `*error` set. */
static Connection *establish(const Settings *s, const char *const *hosts, int64_t count, Val *error) {
    const char *host = PTR(Text, s->host)->data;
    char why[512] = "";
    ray_refuse_unfaked(host);
    int socket = ray_dial(s->host, s->port, s->timeout, hosts, count, error);
    if (socket < 0) return 0;
    Connection *c = ray_alloc(sizeof *c);
    *c = (Connection){ .handle = { 1, destroy, -1 }, .socket = socket };
    pthread_mutex_init(&c->lock, 0);
    if (s->secure) {
        char ask[8] = { 0, 0, 0, 8, 4, (char)210, 22, 47 }; /* SSLRequest */
        char answer = 0;
        if (!write_all(c, ask, 8) || !read_all(c, &answer, 1) || answer != 'S')
            snprintf(why, sizeof why, "the server does not offer TLS");
        else if (!(c->tls = ray_tls_client_in(s->tls, socket, host)))
            snprintf(why, sizeof why, "the TLS handshake failed: check the certificate and the host name");
    }
    if (!why[0] && start(c, s->user, s->database, s->password, why, sizeof why)) return c;
    c->broken = true;
    destroy(&c->handle);
    ray_free(c);
    ray_error(why, error);
    return 0;
}

Val ray_postgres_connect(Val host, int64_t port, Val database, Val user, Val password, int64_t secure,
                          int64_t timeout, Val authority, Val certificate, Val key, const char *const *hosts,
                          int64_t count, Val *error) {
    Settings s;
    const char *refused = 0;
    if (!settle(&s, host, port, database, user, password, secure, timeout, authority, certificate, key, &refused))
        return ray_error(refused, error);
    Connection *c = establish(&s, hosts, count, error);
    forget(&s); /* the session keeps what it needs of the context */
    return c ? VAL(c) : 0;
}

static void close_pool(Handle *h) {
    Pool *pool = (Pool *)h;
    for (int64_t i = 0; i < pool->free; i++) {
        Connection c = { .socket = pool->idle[i].socket, .tls = pool->idle[i].tls };
        goodbye(&c);
    }
    free(pool->idle);
    forget(&pool->settings);
    pthread_mutex_destroy(&pool->lock);
    pthread_cond_destroy(&pool->returned);
}

Val ray_postgres_pool(Val host, int64_t port, Val database, Val user, Val password, int64_t secure,
                       int64_t timeout, Val authority, Val certificate, Val key, int64_t size,
                       const char *const *hosts, int64_t count, Val *error) {
    if (size < 1 || size > POOL_MAXIMUM) return ray_error("the size must be between 1 and 1000", error);
    Settings s;
    const char *refused = 0;
    if (!settle(&s, host, port, database, user, password, secure, timeout, authority, certificate, key, &refused))
        return ray_error(refused, error);
    /* One now, so that wrong settings fail here. The host is checked here too:
     * the ones opened later go to the same place. */
    Connection *first = establish(&s, hosts, count, error);
    if (!first) {
        forget(&s);
        return 0;
    }
    Pool *pool = ray_alloc(sizeof *pool);
    *pool = (Pool){ .handle = { 1, close_pool, -1 }, .settings = s, .size = size, .open = 1, .free = 1,
                    .idle = malloc((size_t)size * sizeof(Idle)) };
    pthread_mutex_init(&pool->lock, 0);
    pthread_cond_init(&pool->returned, 0);
    pool->idle[0] = (Idle){ first->socket, first->tls };
    pthread_mutex_destroy(&first->lock);
    ray_free(first);
    return VAL(pool);
}

/* An idle connection has nothing to say: if it does, the server is gone. */
static bool quiet(Idle idle) {
    struct pollfd ready = { idle.socket, POLLIN, 0 };
    return poll(&ready, 1, 0) == 0;
}

static Val lend(Val pool, Connection *c) {
    ray_retain(pool);
    c->pool = pool;
    return VAL(c);
}

Val ray_postgres_acquire(Val value, Val *error) {
    Pool *pool = PTR(Pool, value);
    struct timespec started, now;
    clock_gettime(CLOCK_MONOTONIC, &started);
    pthread_mutex_lock(&pool->lock);
    for (;;) {
        if (pool->free) {
            Idle idle = pool->idle[--pool->free];
            Connection *c = ray_alloc(sizeof *c);
            *c = (Connection){ .handle = { 1, destroy, -1 }, .socket = idle.socket, .tls = idle.tls, .status = 'I' };
            pthread_mutex_init(&c->lock, 0);
            if (quiet(idle)) {
                pthread_mutex_unlock(&pool->lock);
                return lend(value, c);
            }
            c->broken = true;
            destroy(&c->handle);
            ray_free(c);
            pool->open--;
            continue;
        }
        if (pool->open < pool->size) {
            pool->open++;
            pthread_mutex_unlock(&pool->lock);
            Connection *c = establish(&pool->settings, 0, 0, error);
            if (c) return lend(value, c);
            pthread_mutex_lock(&pool->lock);
            pool->open--;
            pthread_cond_signal(&pool->returned);
            pthread_mutex_unlock(&pool->lock);
            return 0;
        }
        clock_gettime(CLOCK_MONOTONIC, &now);
        const char *why = 0;
        if (ray_cancelled()) why = "cancelled: another task failed";
        else if ((now.tv_sec - started.tv_sec) * 1000 + (now.tv_nsec - started.tv_nsec) / 1000000 >=
                 pool->settings.timeout)
            why = "no connection of the pool became free in time";
        if (why) {
            pthread_mutex_unlock(&pool->lock);
            return ray_error(why, error);
        }
        struct timespec until;
        clock_gettime(CLOCK_REALTIME, &until);
        until.tv_nsec += 50000000;
        if (until.tv_nsec >= 1000000000) until.tv_sec++, until.tv_nsec -= 1000000000;
        pthread_cond_timedwait(&pool->returned, &pool->lock, &until);
    }
}

/* `:name` becomes `$n`, outside texts, identifiers and comments. */
static bool numbered(const char *sql, const Parameter *parameters, size_t count, Buffer *out, char *why, size_t room) {
    bool named = count && parameters[0].name;
    for (const char *p = sql; *p;) {
        const char *end = p;
        if (*p == '\'' || *p == '"') {
            for (end = p + 1; *end && *end != *p; end++) {}
            if (*end) end++;
        } else if (p[0] == '-' && p[1] == '-') {
            end = p + strcspn(p, "\n");
        } else if (p[0] == '/' && p[1] == '*') {
            const char *close = strstr(p + 2, "*/");
            end = close ? close + 2 : p + strlen(p);
        } else if (p[0] == ':' && p[1] == ':') {
            end = p + 2;
        } else if (named && *p == ':' && (isalpha((unsigned char)p[1]) || p[1] == '_')) {
            for (end = p + 1; isalnum((unsigned char)*end) || *end == '_'; end++) {}
            size_t n = (size_t)(end - p) - 1, at = 0;
            while (at < count && (strlen(parameters[at].name) != n || memcmp(parameters[at].name, p + 1, n))) at++;
            if (at == count) return snprintf(why, room, "no parameter is called `%.*s`", (int)n, p + 1), false;
            char mark[24];
            snprintf(mark, sizeof mark, "$%zu", at + 1);
            ray_buffer_str(out, mark);
            p = end;
            continue;
        } else {
            end = p + 1;
        }
        ray_buffer_add(out, p, (size_t)(end - p));
        p = end;
    }
    ray_buffer_add(out, "", 1);
    return true;
}

/* Parse, Bind, Describe, Execute and Sync in one write. */
static bool ask(Connection *c, Val query, Val values, const RayType *type, char *why, size_t room) {
    if (c->broken) return snprintf(why, room, "the connection is broken: open another"), false;
    if (strlen(PTR(Text, query)->data) != (size_t)PTR(Text, query)->len) return snprintf(why, room, "invalid statement"), false;
    size_t count = 0;
    const char *refused = 0;
    Parameter *parameters = ray_parameters(values, type, &count, &refused);
    if (!parameters) return snprintf(why, room, "%s", refused), false;
    if (count > 65535) return ray_free(parameters), snprintf(why, room, "too many parameters"), false;
    Buffer sql = {0};
    if (!numbered(PTR(Text, query)->data, parameters, count, &sql, why, room)) {
        ray_free(parameters);
        ray_free(sql.data);
        return false;
    }
    Buffer out = {0};
    size_t at = begin(&out, 'P');
    put_string(&out, "");
    put_string(&out, sql.data);
    put16(&out, 0);
    finish(&out, at);
    at = begin(&out, 'B');
    put_string(&out, "");
    put_string(&out, "");
    put16(&out, 0); /* every parameter as text */
    put16(&out, (int)count);
    for (size_t i = 0; i < count; i++) {
        const Cell *cell = &parameters[i].cell;
        char number[40];
        if (cell->kind == CELL_NULL) {
            put32(&out, -1);
        } else if (cell->kind == CELL_INTEGER || cell->kind == CELL_FLOAT) {
            if (cell->kind == CELL_INTEGER) snprintf(number, sizeof number, "%lld", (long long)cell->integer);
            else snprintf(number, sizeof number, "%.17g", cell->number);
            put32(&out, (int64_t)strlen(number));
            ray_buffer_str(&out, number);
        } else if (cell->kind == CELL_BYTES) { /* bytea in its hex form */
            put32(&out, (int64_t)cell->length * 2 + 2);
            ray_buffer_str(&out, "\\x");
            for (size_t j = 0; j < cell->length; j++) {
                snprintf(number, sizeof number, "%02x", (unsigned char)cell->data[j]);
                ray_buffer_add(&out, number, 2);
            }
        } else {
            put32(&out, (int64_t)cell->length);
            ray_buffer_add(&out, cell->data, cell->length);
        }
    }
    put16(&out, 0); /* results as text */
    finish(&out, at);
    at = begin(&out, 'D');
    ray_buffer_add(&out, "P", 1);
    put_string(&out, "");
    finish(&out, at);
    at = begin(&out, 'E');
    put_string(&out, "");
    put32(&out, 0);
    finish(&out, at);
    at = begin(&out, 'S');
    finish(&out, at);
    bool sent = write_all(c, out.data, out.len);
    ray_free(out.data);
    ray_free(sql.data);
    ray_free(parameters);
    if (!sent) {
        c->broken = true;
        snprintf(why, room, "could not send to the server");
    }
    return sent;
}

int64_t ray_postgres_executeWith(Val connection, Val query, Val values, const RayType *connection_type,
                                  const RayType *query_type, const RayType *type, Val *error) {
    (void)connection_type;
    (void)query_type;
    Connection *c = PTR(Connection, connection);
    char why[512] = "";
    int64_t changed = 0;
    pthread_mutex_lock(&c->lock);
    if (ask(c, query, values, type, why, sizeof why)) {
        for (;;) {
            char *body;
            size_t n;
            char message = next(c, &body, &n);
            if (!message) {
                c->broken = true;
                snprintf(why, sizeof why, "the server closed the connection");
                break;
            }
            if (message == 'E') server_error(body, n, why, sizeof why);
            if (message == 'C' && strrchr(body, ' ')) changed = strtoll(strrchr(body, ' ') + 1, 0, 10);
            ray_free(body);
            if (message == 'Z') break;
        }
    }
    pthread_mutex_unlock(&c->lock);
    if (why[0]) ray_error(why, error);
    return changed;
}

static int nibble(char c) {
    return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
}

/* A text value as the server spells its type. `scratch` holds decoded bytes. */
static Cell cell_from(const char *data, size_t n, int32_t type, char **scratch) {
    Cell c = { .kind = CELL_TEXT, .data = data, .length = n };
    char copy[64] = "";
    if (n < sizeof copy) memcpy(copy, data, n);
    switch (type) {
    case 16: c.kind = CELL_INTEGER; c.integer = copy[0] == 't'; break;
    case 20: case 21: case 23: case 26: c.kind = CELL_INTEGER; c.integer = strtoll(copy, 0, 10); break;
    case 700: case 701: c.kind = CELL_FLOAT; c.number = strtod(copy, 0); break;
    case 1700: /* numeric: a whole one can be read as an integer */
        if (n && n < sizeof copy && !strchr(copy, '.')) {
            char *end;
            errno = 0;
            long long whole = strtoll(copy, &end, 10);
            if (!errno && !*end) c.kind = CELL_INTEGER, c.integer = whole;
        }
        break;
    case 17: /* bytea */
        if (n >= 2 && data[0] == '\\' && data[1] == 'x') {
            *scratch = ray_alloc(n / 2 + 1);
            size_t length = 0;
            for (size_t i = 2; i + 1 < n; i += 2) (*scratch)[length++] = (char)(nibble(data[i]) << 4 | nibble(data[i + 1]));
            c.kind = CELL_BYTES, c.data = *scratch, c.length = length;
        }
        break;
    }
    return c;
}

typedef struct {
    int32_t *types;
    int *places; /* the column of each field of the row */
    int columns;
} Shape;

static void describe(const char *body, size_t n, const RayType *row, Shape *shape, char *why, size_t room) {
    if (n < 2) return;
    shape->columns = get16(body);
    if (shape->columns < 0) return;
    shape->types = ray_alloc((size_t)shape->columns * sizeof *shape->types + 1);
    const char **names = ray_alloc((size_t)shape->columns * sizeof *names + 1);
    size_t at = 2;
    for (int i = 0; i < shape->columns; i++) {
        size_t length = at < n ? strnlen(body + at, n - at) : 0;
        if (at + length + 19 > n) {
            shape->columns = i;
            break;
        }
        names[i] = body + at;
        at += length + 1;
        shape->types[i] = get32(body + at + 6);
        at += 18;
    }
    int64_t wanted = ray_row_columns(row);
    shape->places = ray_alloc((size_t)wanted * sizeof *shape->places + 1);
    for (int64_t f = 0; f < wanted; f++) {
        const char *name = ray_row_name(row, f);
        shape->places[f] = name ? -1 : 0;
        for (int i = 0; name && i < shape->columns; i++)
            if (!strcasecmp(names[i], name)) shape->places[f] = i;
        if (shape->places[f] < 0) snprintf(why, room, "the result has no column `%s`", name);
    }
    if (!ray_row_name(row, 0) && shape->columns != 1) snprintf(why, room, "one column was expected, not %d", shape->columns);
    ray_free(names);
}

static void read_row(const char *body, size_t n, const RayType *row, const Shape *shape, Val out, char *why, size_t room) {
    if (n < 2 || get16(body) != shape->columns) return;
    int64_t wanted = ray_row_columns(row);
    const char **data = ray_alloc((size_t)shape->columns * sizeof *data + 1);
    int32_t *lengths = ray_alloc((size_t)shape->columns * sizeof *lengths + 1);
    size_t at = 2;
    for (int i = 0; i < shape->columns; i++) {
        int32_t length = at + 4 <= n ? get32(body + at) : -1;
        at += 4;
        if (length >= 0 && (size_t)length > n - (at < n ? at : n)) length = -1;
        lengths[i] = length;
        data[i] = body + at;
        if (length > 0) at += (size_t)length;
    }
    Cell *cells = ray_alloc((size_t)wanted * sizeof *cells + 1);
    char **scratch = ray_alloc((size_t)wanted * sizeof *scratch + 1);
    for (int64_t f = 0; f < wanted; f++) {
        int i = shape->places[f];
        cells[f] = lengths[i] < 0 ? (Cell){ .kind = CELL_NULL } : cell_from(data[i], (size_t)lengths[i], shape->types[i], &scratch[f]);
    }
    Val made;
    if (ray_row(row, cells, &made, why, room)) ray_list_push(out, made);
    for (int64_t f = 0; f < wanted; f++) ray_free(scratch[f]);
    ray_free(scratch);
    ray_free(cells);
    ray_free(lengths);
    ray_free(data);
}

Val ray_postgres_fill(Val connection, Val query, Val values, Val into, const RayType *connection_type,
                       const RayType *query_type, const RayType *type, const RayType *list, Val *error) {
    (void)into;
    (void)connection_type;
    (void)query_type;
    Connection *c = PTR(Connection, connection);
    const RayType *row = list->a;
    char why[512] = "";
    Val out = ray_list_new(0);
    Shape shape = { 0 };
    pthread_mutex_lock(&c->lock);
    if (ask(c, query, values, type, why, sizeof why)) {
        for (;;) {
            char *body;
            size_t n;
            char message = next(c, &body, &n);
            if (!message) {
                c->broken = true;
                snprintf(why, sizeof why, "the server closed the connection");
                break;
            }
            if (message == 'E') server_error(body, n, why, sizeof why);
            else if (message == 'T' && !shape.types) describe(body, n, row, &shape, why, sizeof why);
            else if (message == 'n' && !why[0]) snprintf(why, sizeof why, "the statement returns no rows");
            else if (message == 'D' && shape.places && !why[0]) read_row(body, n, row, &shape, out, why, sizeof why);
            ray_free(body);
            if (message == 'Z') break; /* read to here even after a failure */
        }
    }
    pthread_mutex_unlock(&c->lock);
    ray_free(shape.types);
    ray_free(shape.places);
    if (!why[0]) return out;
    ray_release(out, list);
    return ray_error(why, error);
}

void ray_postgres_hold(void) { ray_shielded++; }

void ray_postgres_resume(void) { ray_shielded--; }
