/* HTTP through libcurl, loaded when first used so that programs without
 * network do not depend on it. */
#include <dlfcn.h>
#include <pthread.h>
#include <string.h>
#include <strings.h>
#include <stdio.h>
#include "rose.h"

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
    ready = curl.init && curl.set && curl.perform && curl.info && curl.cleanup && curl.url && curl.global(3) == 0;
}

static Val failure(const char *message, Val *error) {
    Val out = rose_record(2);
    PTR(Record, out)->fields[0] = 0;
    PTR(Record, out)->fields[1] = rose_cstring(message);
    *error = out;
    return 0;
}

static size_t receive(char *data, size_t size, size_t count, void *buffer) {
    rose_buffer_add(buffer, data, size * count);
    return size * count;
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

static Val request(Val url, const Text *body, const char *const *hosts, int64_t count, Val *error) {
    pthread_once(&once, load);
    if (!ready) return failure("no se pudo cargar libcurl.so.4", error);
    const char *address = PTR(Text, url)->data;
    if (strlen(address) != (size_t)PTR(Text, url)->len) return failure("URL no válida", error);
    if (count && !allowed(address, hosts, count)) return failure("host no permitido por `uses network(...)`", error);
    if (rose_cancelled()) return failure("cancelado: otra tarea falló", error);
    CURL *h = curl.init();
    if (!h) return failure("no se pudo iniciar la petición", error);
    Buffer response = {0};
    curl.set(h, 10002, address);                /* URL */
    curl.set(h, 20011, receive);                /* WRITEFUNCTION */
    curl.set(h, 10001, &response);              /* WRITEDATA */
    curl.set(h, 99, 1L);                        /* NOSIGNAL */
    curl.set(h, 13, 60L);                       /* TIMEOUT */
    curl.set(h, 10318, "http,https");           /* PROTOCOLS_STR */
    curl.set(h, 52, count ? 0L : 1L);           /* FOLLOWLOCATION: not when restricted */
    curl.set(h, 10018, "rose");                 /* USERAGENT */
    curl.set(h, 43, 0L);                        /* NOPROGRESS */
    curl.set(h, 20219, progress);               /* XFERINFOFUNCTION */
    if (body) {
        curl.set(h, 60, (long)body->len);       /* POSTFIELDSIZE */
        curl.set(h, 10015, body->data);         /* POSTFIELDS */
    }
    int code = curl.perform(h);
    long status = 0;
    curl.info(h, 0x200002, &status);            /* RESPONSE_CODE */
    curl.cleanup(h);
    if (code) {
        rose_free(response.data);
        return failure(curl.message(code), error);
    }
    Val out = rose_record(2);
    PTR(Record, out)->fields[0] = status;
    PTR(Record, out)->fields[1] = rose_buffer_text(&response);
    return out;
}

Val rose_http_get(Val url, const char *const *hosts, int64_t count, Val *error) {
    return request(url, 0, hosts, count, error);
}

Val rose_http_post(Val url, Val body, const char *const *hosts, int64_t count, Val *error) {
    return request(url, PTR(Text, body), hosts, count, error);
}
