/* HTTP through libcurl, loaded when first used so that programs without
 * network do not depend on it. */
#include <dlfcn.h>
#include <pthread.h>
#include <string.h>
#include <strings.h>
#include <stdio.h>
#include "rose.h"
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
    ready = curl.init && curl.set && curl.perform && curl.info && curl.cleanup && curl.url && curl.global(3) == 0;
}

typedef struct { Val headers; } Headers;

static Val failure(const char *message, Val *error) {
    Val out = rose_record(2);
    PTR(Record, out)->fields[0] = 0;
    PTR(Record, out)->fields[1] = rose_cstring(message);
    *error = out;
    return 0;
}

static size_t receive(char *data, size_t size, size_t count, void *buffer) {
    Buffer *b = buffer;
    if (b->len + size * count > ROSE_BODY_LIMIT) return 0; /* aborts the transfer */
    rose_buffer_add(b, data, size * count);
    return size * count;
}

static size_t receive_header(char *data, size_t size, size_t count, void *out) {
    size_t n = size * count;
    Headers *h = out;
    /* A status line starts the headers of another response, after a redirect. */
    if (n >= 5 && !memcmp(data, "HTTP/", 5)) {
        rose_release(h->headers, &rose_type_headers);
        h->headers = rose_map_new(&rose_type_text);
    } else {
        rose_header_add(h->headers, data, n);
    }
    return n;
}

static int progress(void *p, long long a, long long b, long long c, long long d) {
    (void)p; (void)a; (void)b; (void)c; (void)d;
    return rose_cancelled();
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
} Options;

/* NULL when a header could smuggle another line into the request. */
static void *header_list(Val headers, bool *valid) {
    void *list = 0;
    *valid = true;
    if (!headers) return 0;
    Map *m = PTR(Map, headers);
    for (int64_t i = 0; i < m->used && *valid; i++) {
        if (!rose_entry(m, i)) continue;
        const Text *name = PTR(Text, m->keys[i]), *value = PTR(Text, m->values[i]);
        if (!rose_header_valid(name, value)) { *valid = false; break; }
        Buffer line = {0};
        rose_buffer_add(&line, name->data, (size_t)name->len);
        rose_buffer_str(&line, value->len ? ": " : ";"); /* `name;` sends it empty */
        rose_buffer_add(&line, value->data, (size_t)value->len);
        list = curl.list_add(list, line.data);
        rose_free(line.data);
    }
    return list;
}

static Val request(Val url, Options options, const char *const *hosts, int64_t count, Val *error) {
    pthread_once(&once, load);
    if (!ready) return failure("could not load libcurl.so.4", error);
    const char *address = PTR(Text, url)->data;
    if (strlen(address) != (size_t)PTR(Text, url)->len) return failure("invalid URL", error);
    if (count && !allowed(address, hosts, count)) return failure("host not allowed by `uses network(...)`", error);
    if (rose_cancelled()) return failure("cancelled: another task failed", error);
    bool valid;
    void *list = header_list(options.headers, &valid);
    if (!valid) { curl.list_free(list); return failure("invalid header", error); }
    CURL *h = curl.init();
    if (!h) { curl.list_free(list); return failure("could not start the request", error); }
    Buffer response = {0};
    Headers headers = { rose_map_new(&rose_type_text) };
    curl.set(h, 10002, address);                /* URL */
    curl.set(h, 20011, receive);                /* WRITEFUNCTION */
    curl.set(h, 10001, &response);              /* WRITEDATA */
    curl.set(h, 20079, receive_header);         /* HEADERFUNCTION */
    curl.set(h, 10029, &headers);               /* HEADERDATA */
    curl.set(h, 99, 1L);                        /* NOSIGNAL */
    curl.set(h, 155, (long)options.timeout);    /* TIMEOUT_MS */
    curl.set(h, 10318, "http,https");           /* PROTOCOLS_STR */
    curl.set(h, 52, count ? 0L : 1L);           /* FOLLOWLOCATION: not when restricted */
    curl.set(h, 10018, "rose");                 /* USERAGENT */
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
        rose_free(response.data);
        rose_release(headers.headers, &rose_type_headers);
        return failure(curl.message(code), error);
    }
    Val out = rose_record(3);
    PTR(Record, out)->fields[0] = status;
    PTR(Record, out)->fields[1] = rose_buffer_text(&response);
    PTR(Record, out)->fields[2] = headers.headers;
    return out;
}

Val rose_http_get(Val url, const char *const *hosts, int64_t count, Val *error) {
    return request(url, (Options){ 0, 0, 0, 60000 }, hosts, count, error);
}

Val rose_http_post(Val url, Val body, const char *const *hosts, int64_t count, Val *error) {
    return request(url, (Options){ 0, PTR(Text, body), 0, 60000 }, hosts, count, error);
}

Val rose_http_request(Val method, Val url, Val body, Val headers, int64_t timeout, const char *const *hosts,
                      int64_t count, Val *error) {
    const Text *name = PTR(Text, method), *content = PTR(Text, body);
    if (!name->len || name->len > 20 || strspn(name->data, "ABCDEFGHIJKLMNOPQRSTUVWXYZ") != (size_t)name->len)
        return failure("invalid method: use `GET`, `PUT`, ...", error);
    if (timeout <= 0) return failure("the timeout must be positive", error);
    return request(url, (Options){ name->data, content->len ? content : 0, headers, timeout }, hosts, count, error);
}
