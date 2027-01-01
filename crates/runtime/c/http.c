/* HTTP through libcurl, loaded when first used so that programs without
 * network do not depend on it. */
#include <ctype.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <stdio.h>
#include <time.h>
#include "ray.h"
#include "http.h"

typedef void CURL;
static struct {
    CURL *(*init)(void);
    int (*set)(CURL *, int, ...);
    int (*perform)(CURL *);
    int (*info)(CURL *, int, ...);
    void (*cleanup)(CURL *);
    const char *(*message)(int);
    int (*global)(long);
    void *(*url)(void);
    int (*url_set)(void *, int, const char *, unsigned);
    int (*url_get)(void *, int, char **, unsigned);
    void (*url_cleanup)(void *);
    void (*release)(void *);
    void *(*list_add)(void *, const char *);
    void (*list_free)(void *);
    int (*pause)(CURL *, int);
    void *(*multi)(void);
    int (*multi_add)(void *, CURL *);
    int (*multi_perform)(void *, int *);
    int (*multi_poll)(void *, void *, unsigned, int, int *);
    void *(*multi_read)(void *, int *);
    int (*multi_remove)(void *, CURL *);
    int (*multi_cleanup)(void *);
} curl;

static int ready;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libcurl.so.4", RTLD_NOW);
    if (!lib) return;
    *(void **)&curl.init = dlsym(lib, "curl_easy_init");
    *(void **)&curl.set = dlsym(lib, "curl_easy_setopt");
    *(void **)&curl.perform = dlsym(lib, "curl_easy_perform");
    *(void **)&curl.info = dlsym(lib, "curl_easy_getinfo");
    *(void **)&curl.cleanup = dlsym(lib, "curl_easy_cleanup");
    *(void **)&curl.message = dlsym(lib, "curl_easy_strerror");
    *(void **)&curl.global = dlsym(lib, "curl_global_init");
    *(void **)&curl.url = dlsym(lib, "curl_url");
    *(void **)&curl.url_set = dlsym(lib, "curl_url_set");
    *(void **)&curl.url_get = dlsym(lib, "curl_url_get");
    *(void **)&curl.url_cleanup = dlsym(lib, "curl_url_cleanup");
    *(void **)&curl.release = dlsym(lib, "curl_free");
    *(void **)&curl.list_add = dlsym(lib, "curl_slist_append");
    *(void **)&curl.list_free = dlsym(lib, "curl_slist_free_all");
    *(void **)&curl.pause = dlsym(lib, "curl_easy_pause");
    *(void **)&curl.multi = dlsym(lib, "curl_multi_init");
    *(void **)&curl.multi_add = dlsym(lib, "curl_multi_add_handle");
    *(void **)&curl.multi_perform = dlsym(lib, "curl_multi_perform");
    *(void **)&curl.multi_poll = dlsym(lib, "curl_multi_poll");
    *(void **)&curl.multi_read = dlsym(lib, "curl_multi_info_read");
    *(void **)&curl.multi_remove = dlsym(lib, "curl_multi_remove_handle");
    *(void **)&curl.multi_cleanup = dlsym(lib, "curl_multi_cleanup");
    ready = curl.init && curl.set && curl.perform && curl.info && curl.cleanup && curl.url && curl.global(3) == 0;
}

typedef struct { Val headers; } Headers;

#define BODY_MAXIMUM ((int64_t)1 << 40)
#define TOO_LARGE "the response is larger than the limit"

typedef struct { Buffer body; size_t limit; bool exceeded; } Sink;

static size_t receive(char *data, size_t size, size_t count, void *out) {
    Sink *sink = out;
    if (size * count > sink->limit - sink->body.len) {
        sink->exceeded = true;
        return 0; /* aborts the transfer */
    }
    ray_buffer_add(&sink->body, data, size * count);
    return size * count;
}

static size_t receive_header(char *data, size_t size, size_t count, void *out) {
    size_t n = size * count;
    Headers *h = out;
    /* A status line starts the headers of another response, after a redirect. */
    if (n >= 5 && !memcmp(data, "HTTP/", 5)) {
        ray_release(h->headers, &ray_type_headers);
        h->headers = ray_map_new(&ray_type_text);
    } else {
        ray_header_add(h->headers, data, n);
    }
    return n;
}

static int progress(void *p, long long a, long long b, long long c, long long d) {
    (void)p; (void)a; (void)b; (void)c; (void)d;
    return ray_cancelled();
}

/* Uses curl's own parser so that the checked host is the one contacted. */
static bool allowed(const char *url, const char *const *hosts, int64_t count) {
    void *handle = curl.url();
    char *host = 0;
    bool ok = false;
    if (handle && !curl.url_set(handle, 0, url, 0) && !curl.url_get(handle, 5, &host, 0))
        for (int64_t i = 0; i < count && !ok; i++) ok = strcasecmp(host, hosts[i]) == 0;
    if (host) curl.release(host);
    if (handle) curl.url_cleanup(handle);
    return ok;
}

typedef struct {
    const char *method;
    const Text *body;
    Val headers; /* Map<Text, Text> or 0 */
    int64_t timeout; /* milliseconds */
    int64_t limit;   /* of the response body */
} Options;

/* The host of a URL, lower-cased, without credentials or port. */
static bool url_host(const char *url, char out[256]) {
    const char *scheme = strstr(url, "://");
    const char *start = scheme ? scheme + 3 : url;
    const char *end = start + strcspn(start, "/?#");
    const char *at = 0;
    for (const char *p = start; p < end; p++)
        if (*p == '@') at = p;
    if (at) start = at + 1;
    if (*start == '[') {
        const char *close = memchr(start, ']', (size_t)(end - start));
        if (!close) return false;
        end = close;
        start++;
    } else {
        const char *colon = memchr(start, ':', (size_t)(end - start));
        if (colon) end = colon;
    }
    size_t n = (size_t)(end - start);
    if (!n || n >= 256) return false;
    for (size_t i = 0; i < n; i++) out[i] = (char)tolower((unsigned char)start[i]);
    out[n] = 0;
    return true;
}

static bool fake_allowed(const char *url, const char *const *hosts, int64_t count) {
    if (!count) return true;
    char host[256];
    if (!url_host(url, host)) return false;
    for (int64_t i = 0; i < count; i++)
        if (!strcasecmp(host, hosts[i])) return true;
    return false;
}

/* The reply a test gave with `http.fake`. */
static Val fake_response(const char *url, Options options, Val *error) {
    const char *method = options.method ? options.method : (options.body ? "POST" : "GET");
    long status;
    const char *body;
    size_t length;
    if (!ray_fake_reply(method, url, &status, &body, &length))
        return ray_status_error("no fake reply matched", error);
    if (length > (size_t)options.limit) return ray_status_error(TOO_LARGE, error);
    Val result = ray_record(3);
    PTR(Record, result)->fields[0] = status;
    PTR(Record, result)->fields[1] = ray_text(body, (int64_t)length);
    PTR(Record, result)->fields[2] = ray_map_new(&ray_type_text);
    return result;
}

/* NULL when a header could smuggle another line into the request. */
static void *header_list(Val headers, bool *valid) {
    void *list = 0;
    *valid = true;
    if (!headers) return 0;
    Map *m = PTR(Map, headers);
    for (int64_t i = 0; i < m->used && *valid; i++) {
        if (!ray_entry(m, i)) continue;
        const Text *name = PTR(Text, m->keys[i]), *value = PTR(Text, m->values[i]);
        if (!ray_header_valid(name, value)) { *valid = false; break; }
        Buffer line = {0};
        ray_buffer_add(&line, name->data, (size_t)name->len);
        ray_buffer_str(&line, value->len ? ": " : ";"); /* `name;` sends it empty */
        ray_buffer_add(&line, value->data, (size_t)value->len);
        list = curl.list_add(list, line.data);
        ray_free(line.data);
    }
    return list;
}

static Val request(Val url, Options options, const char *const *hosts, int64_t count, Val *error) {
    const char *address = PTR(Text, url)->data;
    if (strlen(address) != (size_t)PTR(Text, url)->len) return ray_status_error("invalid URL", error);
    if (ray_http_faked()) {
        if (ray_cancelled()) return ray_status_error("cancelled: another task failed", error);
        if (!fake_allowed(address, hosts, count))
            return ray_status_error("host not allowed by `uses network(...)`", error);
        return fake_response(address, options, error);
    }
    pthread_once(&once, load);
    if (!ready) return ray_status_error("could not load libcurl.so.4", error);
    if (count && !allowed(address, hosts, count)) return ray_status_error("host not allowed by `uses network(...)`", error);
    if (ray_cancelled()) return ray_status_error("cancelled: another task failed", error);
    bool valid;
    void *list = header_list(options.headers, &valid);
    if (!valid) { curl.list_free(list); return ray_status_error("invalid header", error); }
    CURL *h = curl.init();
    if (!h) { curl.list_free(list); return ray_status_error("could not start the request", error); }
    Sink response = { .limit = (size_t)options.limit };
    Headers headers = { ray_map_new(&ray_type_text) };
    curl.set(h, 10002, address);                /* URL */
    curl.set(h, 20011, receive);                /* WRITEFUNCTION */
    curl.set(h, 10001, &response);              /* WRITEDATA */
    curl.set(h, 20079, receive_header);         /* HEADERFUNCTION */
    curl.set(h, 10029, &headers);               /* HEADERDATA */
    curl.set(h, 99, 1L);                        /* NOSIGNAL */
    curl.set(h, 155, (long)options.timeout);    /* TIMEOUT_MS */
    curl.set(h, 10318, "http,https");           /* PROTOCOLS_STR */
    curl.set(h, 52, count ? 0L : 1L);           /* FOLLOWLOCATION: not when restricted */
    curl.set(h, 10018, "ray");                 /* USERAGENT */
    curl.set(h, 43, 0L);                        /* NOPROGRESS */
    curl.set(h, 20219, progress);               /* XFERINFOFUNCTION */
    if (list) curl.set(h, 10023, list);         /* HTTPHEADER */
    if (options.body) {
        curl.set(h, 60, (long)options.body->len); /* POSTFIELDSIZE */
        curl.set(h, 10015, options.body->data);   /* POSTFIELDS */
    }
    if (options.method) curl.set(h, 10036, options.method); /* CUSTOMREQUEST */
    if (options.method && !strcmp(options.method, "HEAD")) curl.set(h, 44, 1L); /* NOBODY */
    int code = curl.perform(h);
    long status = 0;
    curl.info(h, 0x200002, &status);            /* RESPONSE_CODE */
    curl.cleanup(h);
    curl.list_free(list);
    if (code) {
        ray_free(response.body.data);
        ray_release(headers.headers, &ray_type_headers);
        return ray_status_error(response.exceeded ? TOO_LARGE : curl.message(code), error);
    }
    Val out = ray_record(3);
    PTR(Record, out)->fields[0] = status;
    PTR(Record, out)->fields[1] = ray_buffer_text(&response.body);
    PTR(Record, out)->fields[2] = headers.headers;
    return out;
}

Val ray_http_get(Val url, const char *const *hosts, int64_t count, Val *error) {
    return request(url, (Options){ 0, 0, 0, 60000, RAY_BODY_LIMIT }, hosts, count, error);
}

Val ray_http_post(Val url, Val body, const char *const *hosts, int64_t count, Val *error) {
    return request(url, (Options){ 0, PTR(Text, body), 0, 60000, RAY_BODY_LIMIT }, hosts, count, error);
}

static bool method_valid(const Text *name) {
    return name->len && name->len <= 20 && strspn(name->data, "ABCDEFGHIJKLMNOPQRSTUVWXYZ") == (size_t)name->len;
}

Val ray_http_request(Val method, Val url, Val body, Val headers, int64_t timeout, int64_t limit,
                      const char *const *hosts, int64_t count, Val *error) {
    const Text *name = PTR(Text, method), *content = PTR(Text, body);
    if (!method_valid(name))
        return ray_status_error("invalid method: use `GET`, `PUT`, ...", error);
    if (timeout <= 0) return ray_status_error("the timeout must be positive", error);
    if (limit < 0 || limit > BODY_MAXIMUM) return ray_status_error("the limit must be between 0 and 1 TiB", error);
    return request(url, (Options){ name->data, content->len ? content : 0, headers, timeout, limit }, hosts, count,
                   error);
}

/* A request whose bodies travel in parts. libcurl only moves while a call is
 * inside `drive`, and pauses when more is buffered than was taken, so the
 * memory of a stream is bounded whatever the server sends. */
#define BUFFERED (256u << 10)
#define HEADERS_LIMIT (64u << 10)
#define PAUSE 0x10000001

typedef struct {
    Handle handle;
    pthread_mutex_t lock;
    CURL *h;     /* null once closed, and for a faked one */
    void *multi;
    void *list;
    char *method;
    int64_t timeout;
    bool closed, started, follow;
    /* The request body: what `send` still has to hand over. */
    const char *out;
    size_t pending;
    bool uploading, ended, reading_paused;
    /* The response. */
    Buffer in;
    size_t taken, headers_size;
    Val headers;
    long status;
    bool answered, done, writing_paused;
    const char *failed;
    /* Server-sent events. */
    Buffer line, data, event, id;
    bool after_return, first_line;
} Stream;

static size_t upload(char *to, size_t size, size_t count, void *out) {
    Stream *s = out;
    size_t n = size * count;
    if (!s->pending) {
        if (s->ended) return 0;
        s->reading_paused = true;
        return PAUSE;
    }
    if (n > s->pending) n = s->pending;
    memcpy(to, s->out, n);
    s->out += n;
    s->pending -= n;
    return n;
}

static size_t download(char *data, size_t size, size_t count, void *out) {
    Stream *s = out;
    size_t n = size * count;
    s->answered = true;
    if (s->in.len - s->taken >= BUFFERED) {
        s->writing_paused = true;
        return PAUSE;
    }
    if (s->taken) {
        s->in.len -= s->taken;
        memmove(s->in.data, s->in.data + s->taken, s->in.len);
        s->taken = 0;
    }
    ray_buffer_add(&s->in, data, n);
    return n;
}

static size_t download_header(char *data, size_t size, size_t count, void *out) {
    Stream *s = out;
    size_t n = size * count;
    if (s->answered) return n; /* trailers */
    if ((s->headers_size += n) > HEADERS_LIMIT) return 0;
    if (n >= 5 && !memcmp(data, "HTTP/", 5)) {
        ray_release(s->headers, &ray_type_headers);
        s->headers = ray_map_new(&ray_type_text);
    } else if (n <= 2) {
        curl.info(s->h, 0x200002, &s->status); /* RESPONSE_CODE */
        s->answered = s->status >= 200 && !(s->follow && s->status >= 300 && s->status < 400);
    } else {
        ray_header_add(s->headers, data, n);
    }
    return n;
}

static void finish_transfer(Stream *s) {
    if (s->h) {
        curl.multi_remove(s->multi, s->h);
        curl.cleanup(s->h);
        curl.multi_cleanup(s->multi);
        s->h = 0;
    }
    if (s->list) curl.list_free(s->list);
    s->list = 0;
}

static void discard(Stream *s) {
    if (s->closed) return;
    s->closed = true;
    finish_transfer(s);
    ray_free(s->in.data);
    ray_free(s->line.data);
    ray_free(s->data.data);
    ray_free(s->event.data);
    ray_free(s->id.data);
    s->in = s->line = s->data = s->event = s->id = (Buffer){0};
    s->taken = 0;
    free(s->method);
    s->method = 0;
}

static void close_stream(Handle *h) {
    Stream *s = (Stream *)h;
    discard(s);
    ray_release(s->headers, &ray_type_headers);
    pthread_mutex_destroy(&s->lock);
}

/* Sets what depends on whether there is a body to send, and starts. */
static void start(Stream *s, bool body) {
    if (s->started) return;
    s->started = true;
    s->uploading = body;
    s->ended = !body;
    if (!s->h) return;
    if (body) {
        s->follow = false; /* a part already sent cannot be sent again */
        curl.set(s->h, 52, 0L);                    /* FOLLOWLOCATION */
        curl.set(s->h, 46, 1L);                    /* UPLOAD */
        curl.set(s->h, 20012, upload);             /* READFUNCTION */
        curl.set(s->h, 10009, s);                  /* READDATA */
    } else if (!strcmp(s->method, "HEAD")) {
        curl.set(s->h, 44, 1L);                    /* NOBODY */
    } else if (!strcmp(s->method, "POST") || !strcmp(s->method, "PUT") || !strcmp(s->method, "PATCH")) {
        curl.set(s->h, 60, 0L);                    /* POSTFIELDSIZE */
        curl.set(s->h, 10015, "");                 /* POSTFIELDS */
    }
    curl.set(s->h, 10036, s->method);              /* CUSTOMREQUEST */
    curl.multi_add(s->multi, s->h);
}

enum { SENT, ANSWERED, RECEIVED };

static bool reached(const Stream *s, int what) {
    if (s->done) return true;
    if (what == SENT) return !s->pending || s->answered;
    if (what == ANSWERED) return s->answered;
    return s->in.len > s->taken;
}

/* Moves the transfer until `what` happens: null, or why it did not. */
static const char *drive(Stream *s, int what) {
    struct timespec last, now;
    clock_gettime(CLOCK_MONOTONIC, &last);
    size_t held = s->in.len, pending = s->pending, headers = s->headers_size;
    if (!s->h) return s->failed; /* faked, or over */
    if (s->reading_paused || (s->writing_paused && s->in.len - s->taken < BUFFERED)) {
        s->reading_paused = s->writing_paused = false;
        curl.pause(s->h, 0);
    }
    for (bool first = true;; first = false) {
        int running = 0, left = 0;
        /* One turn even when there is something already: it flushes. */
        if (!first && reached(s, what)) break;
        if (ray_cancelled()) return "cancelled: another task failed";
        if (curl.multi_perform(s->multi, &running)) return "could not run the transfer";
        struct { int message; CURL *h; union { void *any; int result; } data; } *over;
        while ((over = curl.multi_read(s->multi, &left))) {
            if (over->message != 1) continue;
            s->done = true;
            if (over->data.result) s->failed = curl.message(over->data.result);
            else {
                curl.info(s->h, 0x200002, &s->status);
                s->answered = true;
            }
        }
        if (reached(s, what)) break;
        clock_gettime(CLOCK_MONOTONIC, &now);
        if (held != s->in.len || pending != s->pending || headers != s->headers_size) {
            held = s->in.len, pending = s->pending, headers = s->headers_size;
            last = now;
        } else if ((now.tv_sec - last.tv_sec) * 1000 + (now.tv_nsec - last.tv_nsec) / 1000000 >= s->timeout) {
            return "timed out";
        }
        curl.multi_poll(s->multi, 0, 0, 100, 0);
    }
    return s->done && !s->answered ? s->failed : 0;
}

static const char *answered(Stream *s) {
    if (s->closed) return "the stream is closed";
    start(s, false);
    if (!s->ended) {
        s->ended = true;
        s->reading_paused = true;
    }
    return s->answered ? 0 : drive(s, ANSWERED);
}

Val ray_http_open(Val method, Val url, Val headers, int64_t timeout, const char *const *hosts, int64_t count,
                   Val *error) {
    const Text *name = PTR(Text, method);
    const char *address = PTR(Text, url)->data;
    if (!method_valid(name)) return ray_status_error("invalid method: use `GET`, `PUT`, ...", error);
    if (strlen(address) != (size_t)PTR(Text, url)->len) return ray_status_error("invalid URL", error);
    if (timeout < 1 || timeout > 86400000) return ray_status_error("the timeout must be between 1 and 86400000", error);
    if (ray_cancelled()) return ray_status_error("cancelled: another task failed", error);
    bool faked = ray_http_faked(), valid = true;
    long status = 0;
    const char *reply = 0;
    size_t reply_length = 0;
    CURL *h = 0;
    void *list = 0;
    if (faked) {
        if (!fake_allowed(address, hosts, count))
            return ray_status_error("host not allowed by `uses network(...)`", error);
        if (!ray_fake_reply(name->data, address, &status, &reply, &reply_length))
            return ray_status_error("no fake reply matched", error);
    } else {
        pthread_once(&once, load);
        if (!ready || !curl.multi || !curl.multi_poll) return ray_status_error("could not load libcurl.so.4", error);
        if (count && !allowed(address, hosts, count))
            return ray_status_error("host not allowed by `uses network(...)`", error);
        list = header_list(headers, &valid);
        if (!valid) { curl.list_free(list); return ray_status_error("invalid header", error); }
        h = curl.init();
        if (!h) { curl.list_free(list); return ray_status_error("could not start the request", error); }
    }
    Stream *s = ray_alloc(sizeof *s);
    *s = (Stream){ .handle = { 1, close_stream, -1 }, .h = h, .list = list, .method = strdup(name->data),
                   .timeout = timeout, .headers = ray_map_new(&ray_type_text), .first_line = true,
                   .follow = !count };
    pthread_mutex_init(&s->lock, 0);
    if (faked) {
        s->status = status;
        s->answered = s->done = true;
        ray_buffer_add(&s->in, reply, reply_length);
        return VAL(s);
    }
    s->multi = curl.multi();
    curl.set(h, 10002, address);                /* URL */
    curl.set(h, 20011, download);               /* WRITEFUNCTION */
    curl.set(h, 10001, s);                      /* WRITEDATA */
    curl.set(h, 20079, download_header);        /* HEADERFUNCTION */
    curl.set(h, 10029, s);                      /* HEADERDATA */
    curl.set(h, 99, 1L);                        /* NOSIGNAL */
    curl.set(h, 156, (long)timeout);            /* CONNECTTIMEOUT_MS */
    curl.set(h, 10318, "http,https");           /* PROTOCOLS_STR */
    curl.set(h, 52, (long)s->follow);           /* FOLLOWLOCATION: not when restricted */
    curl.set(h, 10018, "ray");                 /* USERAGENT */
    if (list) curl.set(h, 10023, list);         /* HTTPHEADER */
    return VAL(s);
}

Val ray_http_send(Val stream, Val data, Val *error) {
    Stream *s = PTR(Stream, stream);
    const Text *part = PTR(Text, data);
    const char *why = 0;
    pthread_mutex_lock(&s->lock);
    if (s->closed) why = "the stream is closed";
    else if (s->started && (!s->uploading || s->ended)) why = "the request body has ended";
    else if (part->len) {
        start(s, true);
        s->out = ray_data(part);
        s->pending = (size_t)part->len;
        if (s->h) why = drive(s, SENT);
        if (s->h && !why && s->pending) why = "the server answered before the body was sent";
        s->out = 0;
        s->pending = 0;
    }
    pthread_mutex_unlock(&s->lock);
    return why ? ray_status_error(why, error) : 0;
}

Val ray_http_response(Val stream, Val *error) {
    Stream *s = PTR(Stream, stream);
    pthread_mutex_lock(&s->lock);
    const char *why = answered(s);
    Val out = 0;
    if (!why) {
        out = ray_record(2);
        ray_retain(s->headers);
        PTR(Record, out)->fields[0] = s->status;
        PTR(Record, out)->fields[1] = s->headers;
    }
    pthread_mutex_unlock(&s->lock);
    return why ? ray_status_error(why, error) : out;
}

/* Waits for something to read: 0 with `*why` null at the end of the body. */
static size_t available(Stream *s, const char **why) {
    *why = answered(s);
    if (!*why && s->in.len == s->taken) *why = drive(s, RECEIVED);
    size_t n = s->closed ? 0 : s->in.len - s->taken;
    /* A body cut short is not one that ended. */
    if (!*why && !n) *why = s->failed;
    return *why ? 0 : n;
}

Val ray_http_receive(Val stream, int64_t limit, Val *error) {
    Stream *s = PTR(Stream, stream);
    if (limit < 1 || limit > (16 << 20)) return ray_status_error("the limit must be between 1 and 16 MiB", error);
    pthread_mutex_lock(&s->lock);
    const char *why = 0;
    size_t n = available(s, &why);
    if (n > (size_t)limit) n = (size_t)limit;
    Val out = 0;
    if (n) {
        out = ray_box(ray_text(s->in.data + s->taken, (int64_t)n));
        s->taken += n;
    }
    pthread_mutex_unlock(&s->lock);
    return why ? ray_status_error(why, error) : out;
}

static Val buffered(const Buffer *b) { return ray_text(b->data ? b->data : "", (int64_t)b->len); }

/* One line of an event stream; true when it completes an event. */
static bool event_line(Stream *s) {
    const char *line = s->line.data ? s->line.data : "";
    size_t n = s->line.len;
    if (s->first_line && n >= 3 && !memcmp(line, "\xef\xbb\xbf", 3)) line += 3, n -= 3;
    s->first_line = false;
    if (!n) {
        if (s->data.len) return true;
        s->event.len = 0;
        return false;
    }
    const char *colon = memchr(line, ':', n);
    size_t name = colon ? (size_t)(colon - line) : n, value = colon ? n - name - 1 : 0;
    const char *text = colon ? colon + 1 : line + n;
    if (value && *text == ' ') text++, value--;
    if (name == 4 && !memcmp(line, "data", 4)) {
        ray_buffer_add(&s->data, text, value);
        ray_buffer_add(&s->data, "\n", 1);
    } else if (name == 5 && !memcmp(line, "event", 5)) {
        s->event.len = 0;
        ray_buffer_add(&s->event, text, value);
    } else if (name == 2 && !memcmp(line, "id", 2) && !memchr(text, 0, value)) {
        s->id.len = 0;
        ray_buffer_add(&s->id, text, value);
    }
    return false;
}

Val ray_http_receiveEvent(Val stream, int64_t limit, Val *error) {
    Stream *s = PTR(Stream, stream);
    if (limit < 1 || limit > (16 << 20)) return ray_status_error("the limit must be between 1 and 16 MiB", error);
    pthread_mutex_lock(&s->lock);
    const char *why = 0;
    Val out = 0;
    while (!out && !why && available(s, &why)) {
        char c = s->in.data[s->taken++];
        bool paired = s->after_return && c == '\n';
        s->after_return = c == '\r';
        if (paired) continue;
        if (c != '\r' && c != '\n') {
            if (s->line.len + s->data.len >= (size_t)limit) why = "the event is larger than the limit";
            else ray_buffer_add(&s->line, &c, 1);
            continue;
        }
        bool complete = event_line(s);
        s->line.len = 0;
        if (!complete) continue;
        s->data.len--; /* the last line end is not part of it */
        if (!ray_utf8(s->data.data, (int64_t)s->data.len) || !ray_utf8(s->event.data, (int64_t)s->event.len) ||
            !ray_utf8(s->id.data, (int64_t)s->id.len)) {
            why = "the event is not valid UTF-8";
        } else {
            Val event = ray_record(3);
            PTR(Record, event)->fields[0] = s->event.len ? buffered(&s->event) : ray_text("message", 7);
            PTR(Record, event)->fields[1] = buffered(&s->data);
            PTR(Record, event)->fields[2] = buffered(&s->id);
            out = ray_box(event);
        }
        s->data.len = s->event.len = 0;
    }
    pthread_mutex_unlock(&s->lock);
    return why ? ray_status_error(why, error) : out;
}

Val ray_http_close(Val stream) {
    Stream *s = PTR(Stream, stream);
    pthread_mutex_lock(&s->lock);
    discard(s);
    pthread_mutex_unlock(&s->lock);
    return 0;
}
