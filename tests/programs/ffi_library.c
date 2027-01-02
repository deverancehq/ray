/* What tests/programs/ffi_library.ray drives. */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

struct Point { int16_t x; int16_t y; };
struct Shape { uint8_t kind; struct Point corners[3]; double scale; float weight; void *next; };

int64_t shape_size(void) { return sizeof(struct Shape); }

int64_t shape_sum(const struct Shape *s) {
    int64_t sum = s->kind + (int64_t)s->scale + (int64_t)s->weight;
    for (int i = 0; i < 3; i++) sum += s->corners[i].x + s->corners[i].y;
    return sum;
}

void shape_grow(struct Shape *s) {
    s->kind++;
    for (int i = 0; i < 3; i++) s->corners[i].x *= 2;
}

int8_t narrow_signed(int8_t a, int16_t b) { return (int8_t)(a + b); }
uint16_t narrow_unsigned(uint8_t a, uint16_t b) { return (uint16_t)(a + b); }
uint64_t huge(void) { return UINT64_MAX; }
float half(float v) { return v / 2; }

void divide(int32_t a, int32_t b, int32_t *quotient, int32_t *remainder) {
    *quotient = a / b;
    *remainder = a % b;
}

void fill(uint8_t *out, uint64_t n) {
    for (uint64_t i = 0; i < n; i++) out[i] = (uint8_t)('a' + i);
}

void squares(int32_t *values, uint32_t n) {
    for (uint32_t i = 0; i < n; i++) values[i] *= values[i];
}

int64_t total_length(const char *const *words, int64_t n) {
    int64_t total = 0;
    for (int64_t i = 0; i < n; i++) total += (int64_t)strlen(words[i]);
    return total;
}

/* An opaque type, handed out through a pointer. */
struct Counter { int64_t value; };
void counter_new(struct Counter **out) { *out = calloc(1, sizeof **out); }
int64_t counter_add(struct Counter *c, int64_t n) { return c->value += n; }
void counter_free(struct Counter *c) { free(c); }

const char *greeting(int64_t which) { return which ? "hello" : 0; }

typedef int32_t (*visit)(int32_t, const char *, void *);
int32_t each(int32_t n, visit f, void *data) {
    int32_t sum = 0;
    for (int32_t i = 0; i < n; i++) sum += f(i, "item", data);
    return sum;
}

typedef void (*listener)(uint32_t, void *);
static listener stored;
static void *stored_data;
void listen(listener f, void *data) { stored = f; stored_data = data; }
void emit(uint32_t value) { stored(value, stored_data); }

struct Info { const char *name; const char *detail; int32_t extra; };
int64_t info_length(const struct Info *info) {
    return (int64_t)strlen(info->name) + (info->detail ? (int64_t)strlen(info->detail) : 0) + info->extra;
}

union Clear { float color[4]; int32_t depth[2]; };
struct Pass { int32_t depth; union Clear clear; };
double pass_sum(const struct Pass *pass) {
    if (pass->depth) return pass->clear.depth[0] + pass->clear.depth[1];
    return pass->clear.color[0] + pass->clear.color[3];
}

struct Vector { float x, y; };
struct Vector vector_add(struct Vector a, struct Vector b) { return (struct Vector){a.x + b.x, a.y + b.y}; }
double clear_first(union Clear clear, int32_t scale) { return clear.color[0] * scale; }

struct Hooks { int32_t (*on_value)(int32_t, void *); void *data; int32_t (*twice)(int32_t); };
int32_t run_hooks(const struct Hooks *hooks, int32_t value) { return hooks->twice(hooks->on_value(value, hooks->data)); }
void both(void (*first)(int32_t, void *), void (*second)(int32_t, void *), void *one, void *two) { first(1, one); second(2, two); }
