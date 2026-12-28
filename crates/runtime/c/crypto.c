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

/* Public keys, through OpenSSL's EVP interface. */
enum { KEY_X25519 = 1034, KEY_ED25519 = 1087 };

static struct {
    void *(*from_private)(int, void *, const unsigned char *, size_t);
    void *(*from_public)(int, void *, const unsigned char *, size_t);
    int (*public_of)(const void *, unsigned char *, size_t *);
    int (*kind)(const void *);
    void (*free_key)(void *);
    void *(*digest_context)(void);
    void (*free_digest)(void *);
    int (*sign_init)(void *, void **, const void *, void *, void *);
    int (*sign)(void *, unsigned char *, size_t *, const unsigned char *, size_t);
    int (*verify_init)(void *, void **, const void *, void *, void *);
    int (*verify)(void *, const unsigned char *, size_t, const unsigned char *, size_t);
    void *(*key_context)(void *, void *);
    void (*free_context)(void *);
    int (*derive_init)(void *);
    int (*set_peer)(void *, void *);
    int (*derive)(void *, unsigned char *, size_t *);
    void *(*memory)(const void *, int);
    void (*free_memory)(void *);
    void *(*read_private)(void *, void *, void *, void *);
    void *(*read_public)(void *, void *, void *, void *);
} keys;

static bool keys_ready;
static pthread_once_t keys_once = PTHREAD_ONCE_INIT;

static void load_keys(void) {
    void *lib = dlopen("libcrypto.so.3", RTLD_NOW);
    if (!lib) return;
#define SYMBOL(field, name) if (!(*(void **)&keys.field = dlsym(lib, name))) return
    SYMBOL(from_private, "EVP_PKEY_new_raw_private_key"); SYMBOL(from_public, "EVP_PKEY_new_raw_public_key");
    SYMBOL(public_of, "EVP_PKEY_get_raw_public_key"); SYMBOL(free_key, "EVP_PKEY_free");
    SYMBOL(digest_context, "EVP_MD_CTX_new"); SYMBOL(free_digest, "EVP_MD_CTX_free");
    SYMBOL(sign_init, "EVP_DigestSignInit"); SYMBOL(sign, "EVP_DigestSign");
    SYMBOL(verify_init, "EVP_DigestVerifyInit"); SYMBOL(verify, "EVP_DigestVerify");
    SYMBOL(key_context, "EVP_PKEY_CTX_new"); SYMBOL(free_context, "EVP_PKEY_CTX_free");
    SYMBOL(derive_init, "EVP_PKEY_derive_init"); SYMBOL(set_peer, "EVP_PKEY_derive_set_peer");
    SYMBOL(derive, "EVP_PKEY_derive"); SYMBOL(memory, "BIO_new_mem_buf"); SYMBOL(free_memory, "BIO_free");
    SYMBOL(read_private, "PEM_read_bio_PrivateKey"); SYMBOL(read_public, "PEM_read_bio_PUBKEY");
    if (!(*(void **)&keys.kind = dlsym(lib, "EVP_PKEY_get_base_id"))) return;
    keys_ready = true;
}

static void need_keys(void) {
    need();
    pthread_once(&keys_once, load_keys);
    if (!keys_ready) rose_panic("could not load libcrypto.so.3", "");
}

static Val refused(const char *message, Val *error) {
    Val out = rose_record(1);
    PTR(Record, out)->fields[0] = rose_cstring(message);
    *error = out;
    return 0;
}

/* The public half of a raw private key of `kind`. */
static Val public_of(int kind, Val private_key, Val *error) {
    need_keys();
    void *key = keys.from_private(kind, 0, DATA(private_key), (size_t)T(private_key)->len);
    if (!key) return refused("a private key is 32 bytes", error);
    unsigned char out[32];
    size_t length = sizeof out;
    int ok = keys.public_of(key, out, &length);
    keys.free_key(key);
    return ok == 1 ? rose_text((const char *)out, (int64_t)length) : refused("could not derive the public key", error);
}

Val rose_crypto_signingPublicKey(Val private_key, Val *error) { return public_of(KEY_ED25519, private_key, error); }
Val rose_crypto_exchangePublicKey(Val private_key, Val *error) { return public_of(KEY_X25519, private_key, error); }

/* Ed25519 takes no separate digest; RSA and ECDSA use SHA-256. */
static Val sign_with(void *key, const void *digest, Val data, Val *error) {
    void *context = keys.digest_context();
    Val out = 0;
    size_t length = 0;
    if (context && keys.sign_init(context, 0, digest, 0, key) == 1 &&
        keys.sign(context, 0, &length, DATA(data), (size_t)T(data)->len) == 1) {
        unsigned char *signature = rose_alloc(length + 1);
        if (keys.sign(context, signature, &length, DATA(data), (size_t)T(data)->len) == 1)
            out = rose_text((const char *)signature, (int64_t)length);
        rose_free(signature);
    }
    keys.free_digest(context);
    keys.free_key(key);
    return out ? out : refused("could not sign with this key", error);
}

static int64_t verify_with(void *key, const void *digest, Val data, Val signature) {
    void *context = keys.digest_context();
    int ok = context && keys.verify_init(context, 0, digest, 0, key) == 1 &&
             keys.verify(context, DATA(signature), (size_t)T(signature)->len, DATA(data), (size_t)T(data)->len) == 1;
    keys.free_digest(context);
    keys.free_key(key);
    return ok;
}

Val rose_crypto_sign(Val data, Val private_key, Val *error) {
    need_keys();
    void *key = keys.from_private(KEY_ED25519, 0, DATA(private_key), (size_t)T(private_key)->len);
    return key ? sign_with(key, 0, data, error) : refused("a private key is 32 bytes", error);
}

int64_t rose_crypto_verify(Val data, Val signature, Val public_key, Val *error) {
    need_keys();
    void *key = keys.from_public(KEY_ED25519, 0, DATA(public_key), (size_t)T(public_key)->len);
    if (!key) return refused("a public key is 32 bytes", error), 0;
    return verify_with(key, 0, data, signature);
}

static void *from_pem(Val pem, bool private_key) {
    void *memory = keys.memory(T(pem)->data, (int)T(pem)->len);
    if (!memory) return 0;
    /* An empty passphrase, so that an encrypted key fails instead of asking. */
    void *key = private_key ? keys.read_private(memory, 0, 0, (void *)"") : keys.read_public(memory, 0, 0, (void *)"");
    keys.free_memory(memory);
    return key;
}

Val rose_crypto_signWithPem(Val data, Val pem, Val *error) {
    need_keys();
    void *key = from_pem(pem, true);
    if (!key) return refused("not a private key in PEM, or it has a passphrase", error);
    return sign_with(key, keys.kind(key) == KEY_ED25519 ? 0 : crypto.digest256(), data, error);
}

int64_t rose_crypto_verifyWithPem(Val data, Val signature, Val pem, Val *error) {
    need_keys();
    void *key = from_pem(pem, false);
    if (!key) return refused("not a public key in PEM", error), 0;
    return verify_with(key, keys.kind(key) == KEY_ED25519 ? 0 : crypto.digest256(), data, signature);
}

Val rose_crypto_sharedSecret(Val private_key, Val public_key, Val *error) {
    need_keys();
    void *mine = keys.from_private(KEY_X25519, 0, DATA(private_key), (size_t)T(private_key)->len);
    void *theirs = keys.from_public(KEY_X25519, 0, DATA(public_key), (size_t)T(public_key)->len);
    void *context = mine ? keys.key_context(mine, 0) : 0;
    unsigned char secret[32];
    size_t length = sizeof secret;
    int ok = context && theirs && keys.derive_init(context) == 1 && keys.set_peer(context, theirs) == 1 &&
             keys.derive(context, secret, &length) == 1;
    keys.free_context(context);
    keys.free_key(mine);
    keys.free_key(theirs);
    return ok ? rose_text((const char *)secret, (int64_t)length) : refused("these are not two 32-byte X25519 keys", error);
}
