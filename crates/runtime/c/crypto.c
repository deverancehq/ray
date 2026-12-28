/* The `crypto` library: OpenSSL's libcrypto, loaded when first used. No
 * primitive is implemented here. */
#include <dlfcn.h>
#include <pthread.h>
#include <sys/random.h>
#include "rose.h"

static struct {
    unsigned char *(*sha256)(const unsigned char *, size_t, unsigned char *);
    unsigned char *(*sha512)(const unsigned char *, size_t, unsigned char *);
    const void *(*digest256)(void);
    unsigned char *(*hmac)(const void *, const void *, int, const unsigned char *, size_t, unsigned char *, unsigned *);
    int (*same)(const void *, const void *, size_t);
} crypto;

static bool ready;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libcrypto.so.3", RTLD_NOW);
    if (!lib) return;
    *(void **)&crypto.sha256 = dlsym(lib, "SHA256");
    *(void **)&crypto.sha512 = dlsym(lib, "SHA512");
    *(void **)&crypto.digest256 = dlsym(lib, "EVP_sha256");
    *(void **)&crypto.hmac = dlsym(lib, "HMAC");
    *(void **)&crypto.same = dlsym(lib, "CRYPTO_memcmp");
    ready = crypto.sha256 && crypto.sha512 && crypto.digest256 && crypto.hmac && crypto.same;
}

static void need(void) {
    pthread_once(&once, load);
    if (!ready) rose_panic("could not load libcrypto.so.3", "");
}

#define T(v) PTR(Text, v)
#define DATA(v) ((const unsigned char *)T(v)->data)

Val rose_crypto_sha256(Val data) {
    need();
    unsigned char out[32];
    crypto.sha256(DATA(data), (size_t)T(data)->len, out);
    return rose_text((const char *)out, sizeof out);
}

Val rose_crypto_sha512(Val data) {
    need();
    unsigned char out[64];
    crypto.sha512(DATA(data), (size_t)T(data)->len, out);
    return rose_text((const char *)out, sizeof out);
}

Val rose_crypto_hmacSha256(Val key, Val data) {
    need();
    unsigned char out[32];
    unsigned length = 0;
    if (!crypto.hmac(crypto.digest256(), T(key)->data, (int)T(key)->len, DATA(data), (size_t)T(data)->len, out, &length))
        rose_panic("HMAC failed", "");
    return rose_text((const char *)out, length);
}

int64_t rose_crypto_equal(Val first, Val second) {
    need();
    return T(first)->len == T(second)->len && !crypto.same(T(first)->data, T(second)->data, (size_t)T(first)->len);
}

Val rose_crypto_randomBytes(int64_t count) {
    if (count < 0 || count > (1 << 20)) rose_panic("`randomBytes` takes from 0 to 1 MiB", "");
    Val out = rose_text("", 0);
    Buffer b = {0};
    char chunk[256];
    for (int64_t left = count; left > 0;) {
        size_t wanted = left < (int64_t)sizeof chunk ? (size_t)left : sizeof chunk;
        if (getrandom(chunk, wanted, 0) != (ssize_t)wanted) rose_panic("no randomness available", "");
        rose_buffer_add(&b, chunk, wanted);
        left -= (int64_t)wanted;
    }
    rose_release(out, &rose_type_text);
    return rose_buffer_text(&b);
}
