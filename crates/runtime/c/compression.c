/* The `compression` library: gzip through the system's zlib. */
#include <dlfcn.h>
#include <pthread.h>
#include "ray.h"

#define LIMIT (1 << 30)

/* `z_stream` of zlib.h, whose layout is fixed by its ABI. */
typedef struct {
    const unsigned char *next_in;
    unsigned avail_in;
    unsigned long total_in;
    unsigned char *next_out;
    unsigned avail_out;
    unsigned long total_out;
    const char *msg;
    void *state, *zalloc, *zfree, *opaque;
    int data_type;
    unsigned long adler, reserved;
} Stream;

enum { NO_FLUSH = 0, FINISH = 4, OK = 0, STREAM_END = 1, BUF_ERROR = -5, DEFLATED = 8, GZIP = 15 + 16 };

static struct {
    int (*deflate_init)(Stream *, int, int, int, int, int, const char *, int);
    int (*deflate)(Stream *, int);
    int (*deflate_end)(Stream *);
    int (*inflate_init)(Stream *, int, const char *, int);
    int (*inflate)(Stream *, int);
    int (*inflate_reset)(Stream *);
    int (*inflate_end)(Stream *);
    const char *(*version)(void);
} zlib;

static bool loaded;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libz.so.1", RTLD_NOW);
    if (!lib) return;
    *(void **)&zlib.deflate_init = dlsym(lib, "deflateInit2_");
    *(void **)&zlib.deflate = dlsym(lib, "deflate");
    *(void **)&zlib.deflate_end = dlsym(lib, "deflateEnd");
    *(void **)&zlib.inflate_init = dlsym(lib, "inflateInit2_");
    *(void **)&zlib.inflate = dlsym(lib, "inflate");
    *(void **)&zlib.inflate_reset = dlsym(lib, "inflateReset");
    *(void **)&zlib.inflate_end = dlsym(lib, "inflateEnd");
    *(void **)&zlib.version = dlsym(lib, "zlibVersion");
    loaded = zlib.deflate_init && zlib.deflate && zlib.deflate_end && zlib.inflate_init && zlib.inflate &&
             zlib.inflate_reset && zlib.inflate_end && zlib.version;
}

static bool ready(void) {
    pthread_once(&once, load);
    return loaded;
}

/* Room for more output, up to one byte past `limit` to see that it is passed. */
static void room(Buffer *out, Stream *s, size_t limit) {
    static const char blank[1 << 16];
    size_t more = limit + 1 - out->len < sizeof blank ? limit + 1 - out->len : sizeof blank;
    ray_buffer_add(out, blank, more);
    out->len -= more;
    s->next_out = (unsigned char *)out->data + out->len;
    s->avail_out = (unsigned)more;
}

Val ray_compression_compress(Val data, int64_t level, Val *error) {
    const Text *in = PTR(Text, data);
    if (level < 0 || level > 9) return ray_error("the level must be between 0 and 9", error);
    if (in->len > LIMIT) return ray_error("at most 1 GiB is compressed at once", error);
    if (!ready()) return ray_error("could not load libz.so.1", error);
    Stream s = {0};
    if (zlib.deflate_init(&s, (int)level, DEFLATED, GZIP, 8, 0, zlib.version(), (int)sizeof s) != OK)
        return ray_error("could not set up zlib", error);
    s.next_in = (const unsigned char *)ray_data(in);
    s.avail_in = (unsigned)in->len;
    Buffer out = {0};
    int code;
    do {
        room(&out, &s, (size_t)LIMIT * 2);
        unsigned before = s.avail_out;
        code = zlib.deflate(&s, FINISH);
        out.len += before - s.avail_out;
    } while (code == OK || code == BUF_ERROR);
    zlib.deflate_end(&s);
    Val result = code == STREAM_END ? ray_text(out.data, (int64_t)out.len) : ray_error("could not compress", error);
    ray_free(out.data);
    return result;
}

Val ray_compression_decompress(Val data, int64_t limit, Val *error) {
    const Text *in = PTR(Text, data);
    if (limit < 0 || limit > LIMIT) return ray_error("the limit must be between 0 and 1 GiB", error);
    if (in->len > LIMIT) return ray_error("at most 1 GiB is decompressed at once", error);
    if (!ready()) return ray_error("could not load libz.so.1", error);
    Stream s = {0};
    if (zlib.inflate_init(&s, GZIP, zlib.version(), (int)sizeof s) != OK)
        return ray_error("could not set up zlib", error);
    s.next_in = (const unsigned char *)ray_data(in);
    s.avail_in = (unsigned)in->len;
    Buffer out = {0};
    const char *why = 0;
    while (!why) {
        room(&out, &s, (size_t)limit);
        unsigned before = s.avail_out;
        int code = zlib.inflate(&s, NO_FLUSH);
        out.len += before - s.avail_out;
        if (out.len > (size_t)limit) why = "the decompressed data is larger than the limit";
        else if (code == STREAM_END) {
            /* Several members one after another are one file. */
            if (!s.avail_in) break;
            if (zlib.inflate_reset(&s) != OK) why = "could not set up zlib";
        } else if (code == BUF_ERROR && !s.avail_in) why = "the data ends too soon";
        else if (code != OK) why = "the data is not valid gzip";
    }
    zlib.inflate_end(&s);
    Val result = why ? ray_error(why, error) : ray_text(out.data ? out.data : "", (int64_t)out.len);
    ray_free(out.data);
    return result;
}
