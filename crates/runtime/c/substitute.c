/* What a test puts in place of the world with `with`. Copies are kept in plain
 * memory, so that a test owns nothing once it ends. */
#include <fcntl.h>
#include <ftw.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/stat.h>
#include <unistd.h>
#include "ray.h"

typedef struct { char *method, *url, *body; size_t body_len; long status; } Reply;
typedef struct { char *name, *value; } Variable;

static struct {
    bool http, clock, random, environment;
    Reply *replies;
    int64_t reply_count;
    int64_t now;
    int64_t seed;
    Variable *variables;
    int64_t variable_count;
    char temporary[64];
    int previous; /* the directory to go back to */
} fake = { .previous = -1 };

static char *copy(Val text) {
    size_t n = (size_t)PTR(Text, text)->len;
    char *out = calloc(n + 1, 1);
    if (!out) ray_panic("out of memory", "");
    memcpy(out, PTR(Text, text)->data, n);
    return out;
}

static int erase(const char *path, const struct stat *s, int kind, struct FTW *walk) {
    (void)s, (void)kind, (void)walk;
    return remove(path);
}

void ray_substitutes_reset(void) {
    for (int64_t i = 0; i < fake.reply_count; i++) {
        free(fake.replies[i].method);
        free(fake.replies[i].url);
        free(fake.replies[i].body);
    }
    for (int64_t i = 0; i < fake.variable_count; i++) {
        free(fake.variables[i].name);
        free(fake.variables[i].value);
    }
    free(fake.replies);
    free(fake.variables);
    if (fake.previous >= 0) {
        if (fchdir(fake.previous)) ray_panic("could not leave the temporary directory", "");
        close(fake.previous);
        nftw(fake.temporary, erase, 16, FTW_DEPTH | FTW_PHYS);
    }
    memset(&fake, 0, sizeof fake);
    fake.previous = -1;
}

/* `http.FakeReply { url, status, body, method }` */
void ray_http_fake(Val replies) {
    List *list = PTR(List, replies);
    fake.http = true;
    fake.reply_count = list->len;
    fake.replies = calloc((size_t)list->len + 1, sizeof *fake.replies);
    if (!fake.replies) ray_panic("out of memory", "");
    for (int64_t i = 0; i < list->len; i++) {
        Val *fields = PTR(Record, list->items[i])->fields;
        fake.replies[i] = (Reply){ .url = copy(fields[0]), .status = (long)fields[1], .body = copy(fields[2]),
                                   .body_len = (size_t)PTR(Text, fields[2])->len, .method = copy(fields[3]) };
    }
}

bool ray_http_faked(void) { return fake.http; }

/* The first reply for the method and URL; `*` stands for any. */
bool ray_fake_reply(const char *method, const char *url, long *status, const char **body, size_t *body_len) {
    for (int64_t i = 0; i < fake.reply_count; i++) {
        const Reply *r = &fake.replies[i];
        if (strcmp(r->method, "*") && strcasecmp(r->method, method)) continue;
        if (strcmp(r->url, "*") && strcmp(r->url, url)) continue;
        *status = r->status;
        *body = r->body;
        *body_len = r->body_len;
        return true;
    }
    return false;
}

/* A connection that no substitute answers must not reach the real network. */
void ray_refuse_unfaked(const char *what) {
    char message[1024];
    if (!fake.http) return;
    snprintf(message, sizeof message, "this test fakes HTTP, so it cannot open a real connection: %s", what);
    ray_panic(message, "");
}

void ray_time_fixed(int64_t at) {
    fake.clock = true;
    fake.now = at;
}

bool ray_clock_faked(int64_t *now) {
    if (fake.clock) *now = __atomic_load_n(&fake.now, __ATOMIC_RELAXED);
    return fake.clock;
}

/* Sleeping under a fixed clock only moves it forward. */
bool ray_clock_advance(int64_t milliseconds) {
    if (fake.clock && milliseconds > 0) __atomic_fetch_add(&fake.now, milliseconds, __ATOMIC_RELAXED);
    return fake.clock;
}

void ray_random_seeded(int64_t seed) {
    fake.random = true;
    fake.seed = seed;
}

bool ray_random_faked(uint64_t *out) {
    if (!fake.random) return false;
    /* splitmix64 */
    uint64_t x = (uint64_t)__atomic_add_fetch(&fake.seed, (int64_t)0x9E3779B97F4A7C15ull, __ATOMIC_RELAXED);
    x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9ull;
    x = (x ^ (x >> 27)) * 0x94D049BB133111EBull;
    *out = x ^ (x >> 31);
    return true;
}

void ray_environment_fake(Val values) {
    Map *map = PTR(Map, values);
    fake.environment = true;
    fake.variables = calloc((size_t)map->used + 1, sizeof *fake.variables);
    if (!fake.variables) ray_panic("out of memory", "");
    for (int64_t i = 0; i < map->used; i++) {
        if (!ray_entry(map, i)) continue;
        fake.variables[fake.variable_count++] = (Variable){ copy(map->keys[i]), copy(map->values[i]) };
    }
}

bool ray_environment_faked(const char *name, const char **value) {
    if (!fake.environment) return false;
    *value = 0;
    for (int64_t i = 0; i < fake.variable_count; i++)
        if (!strcmp(fake.variables[i].name, name)) *value = fake.variables[i].value;
    return true;
}

/* Whether a path stays below the temporary directory. */
static bool below(const char *path) {
    if (path[0] == '/') return false;
    for (const char *part = path; part; part = strchr(part, '/')) {
        if (*part == '/') part++;
        if (part[0] == '.' && part[1] == '.' && (!part[2] || part[2] == '/')) return false;
    }
    return true;
}

void ray_confine_path(const char *path) {
    char message[1024];
    if (fake.previous < 0 || below(path)) return;
    snprintf(message, sizeof message, "`files.temporary` only reaches relative paths inside it, not %s", path);
    ray_panic(message, "");
}

void ray_files_temporary(Val contents) {
    static bool registered;
    if (!registered) registered = !atexit(ray_substitutes_reset);
    strcpy(fake.temporary, "/tmp/ray-test-XXXXXX");
    int previous = open(".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (previous < 0 || !mkdtemp(fake.temporary) || chdir(fake.temporary))
        ray_panic("could not make a temporary directory", "");
    fake.previous = previous;
    Map *map = PTR(Map, contents);
    for (int64_t i = 0; i < map->used; i++) {
        if (!ray_entry(map, i)) continue;
        char *path = copy(map->keys[i]);
        ray_confine_path(path);
        for (char *slash = strchr(path, '/'); slash; slash = strchr(slash + 1, '/')) {
            *slash = 0;
            mkdir(path, 0700);
            *slash = '/';
        }
        const Text *content = PTR(Text, map->values[i]);
        FILE *file = fopen(path, "wb");
        bool written = file && fwrite(content->data, 1, (size_t)content->len, file) == (size_t)content->len;
        if ((file && fclose(file)) || !written) {
            char message[1024];
            snprintf(message, sizeof message, "could not write the temporary file %s", path);
            ray_panic(message, "");
        }
        free(path);
    }
}
