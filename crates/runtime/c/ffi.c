/* The C boundary (codegen/src/ffi.rs): values copied to and from memory laid
 * out as C does, checked on the way, callbacks and run-time loading. */
#include "ray.h"
#include <dlfcn.h>
#include <float.h>
#include <math.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

/* The descriptors the compiler writes. */
enum { C_SIGNED, C_UNSIGNED, C_FLOAT, C_BOOLEAN, C_TEXT, C_POINTER, C_NULLABLE, C_STRUCT, C_ARRAY, C_UNION };
typedef struct RayC RayC;
typedef struct { int64_t offset; const RayC *type; } RayCField;
struct RayC {
    int64_t kind;
    int64_t size;
    int64_t count; /* fields of a struct, items of an array */
    const RayC *item;
    const RayCField *fields;
};

static void *zeroed(int64_t count, int64_t size) {
    void *out = calloc(count > 0 ? (size_t)count : 1, size > 0 ? (size_t)size : 1);
    if (!out) ray_panic("out of memory", "");
    return out;
}

/* Where the next text of the struct being built goes, so that one `free` takes
 * the struct and its strings. Null: each text is allocated on its own. */
static _Thread_local char *texts;

static int64_t text_bytes(const RayC *type, Val v) {
    int64_t total = 0;
    switch (type->kind) {
    case C_TEXT: return PTR(Text, v)->len + 1;
    case C_NULLABLE: return v ? text_bytes(type->item, PTR(Box, v)->value) : 0;
    case C_STRUCT:
        for (int64_t i = 0; i < type->count; i++) total += text_bytes(type->fields[i].type, PTR(Record, v)->fields[i]);
        return total;
    case C_ARRAY:
        for (int64_t i = 0; i < PTR(List, v)->len; i++) total += text_bytes(type->item, PTR(List, v)->items[i]);
        return total;
    default: return 0;
    }
}

void ray_c_store(const RayC *type, void *to, Val v, const char *at) {
    switch (type->kind) {
    case C_SIGNED:
    case C_UNSIGNED: {
        int bits = (int)type->size * 8;
        if (type->kind == C_SIGNED) {
            if (bits < 64 && (v < -((int64_t)1 << (bits - 1)) || v >= (int64_t)1 << (bits - 1)))
                ray_panic("the value does not fit the C integer", at);
        } else if (v < 0 || (bits < 64 && v >= (int64_t)1 << bits)) {
            ray_panic("the value does not fit the unsigned C integer", at);
        }
        /* Every supported target is little-endian. */
        memcpy(to, &v, (size_t)type->size);
        break;
    }
    case C_FLOAT: {
        double wide;
        memcpy(&wide, &v, sizeof wide);
        if (type->size == 8) {
            memcpy(to, &wide, sizeof wide);
            break;
        }
        if (isfinite(wide) && fabs(wide) > FLT_MAX) ray_panic("the value does not fit a Float32", at);
        float narrow = (float)wide;
        memcpy(to, &narrow, sizeof narrow);
        break;
    }
    case C_BOOLEAN:
    case C_POINTER: memcpy(to, &v, 8); break;
    case C_TEXT: {
        const Text *text = PTR(Text, v);
        if (memchr(text->data, 0, (size_t)text->len)) ray_panic("a Text with a zero byte would be cut short in C", at);
        char *copy = texts ? texts : zeroed(text->len + 1, 1);
        if (texts) texts += text->len + 1;
        memcpy(copy, text->data, (size_t)text->len);
        memcpy(to, &copy, sizeof copy);
        break;
    }
    case C_NULLABLE:
        if (v) ray_c_store(type->item, to, PTR(Box, v)->value, at);
        else memset(to, 0, 8);
        break;
    case C_STRUCT:
        for (int64_t i = 0; i < type->count; i++)
            ray_c_store(type->fields[i].type, (char *)to + type->fields[i].offset, PTR(Record, v)->fields[i], at);
        break;
    case C_UNION: {
        const Union *value = PTR(Union, v);
        const RayC *member = type->fields[value->tag].type;
        memset(to, 0, (size_t)type->size);
        ray_c_store(member, to, value->fields[0], at);
        break;
    }
    case C_ARRAY: {
        const List *list = PTR(List, v);
        if (list->len != type->count) ray_panic("a C array takes exactly as many items as it has", at);
        for (int64_t i = 0; i < type->count; i++)
            ray_c_store(type->item, (char *)to + i * type->item->size, list->items[i], at);
        break;
    }
    }
}

/* An owned Ray value from C memory. */
Val ray_c_load(const RayC *type, const void *from, const char *at) {
    Val v = 0;
    switch (type->kind) {
    case C_SIGNED:
    case C_UNSIGNED: {
        memcpy(&v, from, (size_t)type->size);
        int unused = 64 - (int)type->size * 8;
        if (type->kind == C_SIGNED) return (Val)((uint64_t)v << unused) >> unused;
        if (v < 0 && !unused) ray_panic("an unsigned C integer does not fit Integer", at);
        return v;
    }
    case C_FLOAT: {
        double wide;
        if (type->size == 8) {
            memcpy(&wide, from, sizeof wide);
        } else {
            float narrow;
            memcpy(&narrow, from, sizeof narrow);
            wide = narrow;
        }
        memcpy(&v, &wide, sizeof v);
        return v;
    }
    case C_BOOLEAN:
        memcpy(&v, from, 8);
        return v != 0;
    case C_POINTER:
        memcpy(&v, from, 8);
        if (!v) ray_panic("C gave a null pointer where it is never null: declare it `Pointer<T>?`", at);
        return v;
    case C_TEXT: {
        const char *text;
        memcpy(&text, from, sizeof text);
        if (!text) ray_panic("C gave a null Text: declare it `Text?`", at);
        size_t n = strlen(text);
        if (!ray_utf8(text, (int64_t)n)) ray_panic("C gave a Text that is not UTF-8", at);
        return ray_text(text, (int64_t)n);
    }
    case C_NULLABLE: {
        void *pointer;
        memcpy(&pointer, from, sizeof pointer);
        return pointer ? ray_box(ray_c_load(type->item, from, at)) : 0;
    }
    case C_STRUCT:
        v = ray_record(type->count);
        for (int64_t i = 0; i < type->count; i++)
            PTR(Record, v)->fields[i] =
                ray_c_load(type->fields[i].type, (const char *)from + type->fields[i].offset, at);
        return v;
    case C_ARRAY:
        v = ray_list_new(type->count);
        for (int64_t i = 0; i < type->count; i++)
            ray_list_push(v, ray_c_load(type->item, (const char *)from + i * type->item->size, at));
        return v;
    }
    return v;
}

/* Frees what `ray_c_store` allocated inside a slot: the copy of a Text. */
void ray_c_drop(const RayC *type, void *slot) {
    if (type->kind == C_NULLABLE) type = type->item;
    if (type->kind == C_TEXT) free(*(char **)slot);
}

/* `count` values in one block, followed by the texts their structs hold. */
static char *build(const RayC *type, const Val *values, int64_t count, const char *at) {
    bool owns = type->kind == C_STRUCT;
    int64_t extra = 0;
    for (int64_t i = 0; owns && i < count; i++) extra += text_bytes(type, values[i]);
    char *out = zeroed(count * type->size + extra, 1);
    if (extra) texts = out + count * type->size;
    for (int64_t i = 0; i < count; i++) ray_c_store(type, out + i * type->size, values[i], at);
    texts = 0;
    return out;
}

void *ray_c_new(const RayC *type, Val v, const char *at) { return build(type, &v, 1, at); }

void *ray_c_new_optional(const RayC *type, Val v, const char *at) {
    return v ? ray_c_new(type, PTR(Box, v)->value, at) : 0;
}

/* Structs and numbers hold no memory of their own. */
void ray_c_free(const RayC *type, void *memory) {
    (void)type;
    free(memory);
}

void *ray_c_array(const RayC *item, Val v, const char *at) {
    const List *list = PTR(List, v);
    return build(item, list->items, list->len, at);
}

Val ray_c_array_load(const RayC *item, const void *from, Val old, const char *at) {
    int64_t n = PTR(List, old)->len;
    Val out = ray_list_new(n);
    for (int64_t i = 0; i < n; i++) ray_list_push(out, ray_c_load(item, (const char *)from + i * item->size, at));
    return out;
}

void ray_c_array_free(const RayC *item, void *memory, Val list) {
    for (int64_t i = 0; i < PTR(List, list)->len; i++) ray_c_drop(item, (char *)memory + i * item->size);
    free(memory);
}

void *ray_c_allocate(const RayC *item, int64_t count, const char *at) {
    if (count < 1) ray_panic("allocate at least one value", at);
    void *out = calloc((size_t)count, (size_t)item->size);
    if (!out) ray_panic("out of memory", at);
    return out;
}

void ray_ffi_free(void *memory) { free(memory); }

void *ray_c_bytes(Val data) { return ray_data(PTR(Text, data)); }

/* A `mutable` Bytes that C writes in place, so it must not be shared. */
void *ray_c_bytes_mutable(Val *variable) {
    static const RayType type = { K_BYTES, "Bytes", 0, 0, 0, 0, 0 };
    ray_unique(variable, &type);
    return ray_data(PTR(Text, *variable));
}

/* Lists and Bytes both count right after the reference count. */
int64_t ray_c_length(Val v) { return PTR(int64_t, v)[1]; }

/* Callbacks. C keeps a number, not an address, so that a call after the release
 * is found out instead of running freed memory. */
typedef struct {
    Val function; /* 0 when free */
    uint32_t generation;
    uint64_t owner;
} Registration;
static Registration *registrations;
static int64_t registration_count;
static pthread_mutex_t registry = PTHREAD_MUTEX_INITIALIZER;

/* Not `pthread_self`, whose value a later thread gets again after a join. */
static uint64_t thread_serial(void) {
    static uint64_t next;
    static _Thread_local uint64_t mine;
    if (!mine) mine = __atomic_add_fetch(&next, 1, __ATOMIC_RELAXED);
    return mine;
}
static const RayType function_type = { K_FUNCTION, "Function", 0, 0, 0, 0, 0 };

/* The registration of `id`, with the registry locked; panics when it is gone
 * or belongs to another thread. */
static Registration *registration(int64_t id, const char *at) {
    pthread_mutex_lock(&registry);
    int64_t index = (id & 0xffffffff) - 1;
    Registration *found = index >= 0 && index < registration_count ? &registrations[index] : 0;
    const char *wrong = 0;
    if (!found || !found->function || found->generation != (uint32_t)((uint64_t)id >> 32))
        wrong = "a callback was used after its release";
    else if (found->owner != thread_serial())
        wrong = "a callback was used from a thread other than the one that registered it";
    if (wrong) {
        pthread_mutex_unlock(&registry);
        ray_panic(wrong, at);
    }
    return found;
}

int64_t ray_c_retain(Val function) {
    ray_retain(function);
    pthread_mutex_lock(&registry);
    int64_t index = 0;
    while (index < registration_count && registrations[index].function) index++;
    if (index == registration_count) {
        int64_t count = registration_count ? registration_count * 2 : 8;
        Registration *grown = realloc(registrations, (size_t)count * sizeof *grown);
        if (!grown) ray_panic("out of memory", "");
        memset(grown + registration_count, 0, (size_t)(count - registration_count) * sizeof *grown);
        registrations = grown;
        registration_count = count;
    }
    Registration *slot = &registrations[index];
    slot->function = function;
    slot->generation = (slot->generation + 1) & 0x7fffffff;
    slot->owner = thread_serial();
    int64_t id = (int64_t)slot->generation << 32 | (index + 1);
    pthread_mutex_unlock(&registry);
    return id;
}

void ray_c_release(int64_t id, const char *at) {
    Registration *found = registration(id, at);
    Val function = found->function;
    found->function = 0;
    pthread_mutex_unlock(&registry);
    ray_release(function, &function_type);
}

/* What a trampoline calls first. A panic cannot unwind through C frames, so it
 * ends the program, and a cancelled task finishes the callback. */
Val ray_c_enter(int64_t data, jmp_buf **outer) {
    Registration *found = registration(data, "");
    Val function = found->function;
    /* It may release itself while it runs. */
    ray_retain(function);
    pthread_mutex_unlock(&registry);
    *outer = ray_recovery;
    ray_recovery = 0;
    ray_shielded++;
    return function;
}

void ray_c_leave(Val function, jmp_buf **outer) {
    ray_release(function, &function_type);
    ray_shielded--;
    ray_recovery = *outer;
}

/* Libraries stay loaded: addresses from them may be anywhere. */
Val ray_ffi_symbol(Val library, Val name, Val *error) {
    void *handle = dlopen(PTR(Text, library)->data, RTLD_NOW | RTLD_LOCAL);
    if (!handle) {
        const char *why = dlerror();
        return ray_error(why ? why : "the library could not be loaded", error);
    }
    void *found = dlsym(handle, PTR(Text, name)->data);
    return found ? ray_box(VAL(found)) : 0;
}
