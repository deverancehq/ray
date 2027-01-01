/* `parallel`: one task at a time per worker; the first failure cancels the rest. */
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include "ray.h"

typedef struct Group {
    struct Group *parent;
    int cancelled;
    int64_t first_failure;
    /* Whoever waits can survive a panic, so the tasks must too. */
    bool recovers;
    int panicked;
    /* Inherited from the caller of the block: see `ray_shielded`. */
    int shield;
    /* A task was stopped in the middle of computing and left no result. */
    int abandoned;
} Group;

typedef struct {
    Group *group;
    int64_t (*run)(Val *);
    Val *env;
    int64_t index;
} Task;

typedef struct {
    Group *group;
    Task *tasks;
    int64_t count;
    int64_t next;
} Pool;

static _Thread_local Group *current;

/* Groups that are being cancelled. Loops look at it, so that a program with no
 * failure pays one load per iteration. */
int ray_cancelling;
/* Above zero inside a transaction, which a task must leave by itself. */
_Thread_local int ray_shielded;
/* Where a cancelled task is abandoned: set while this thread runs tasks. */
static _Thread_local jmp_buf *abandon_to;
static _Thread_local RayFrame *abandon_mark;

static void cancel(Group *group) {
    if (!__atomic_exchange_n(&group->cancelled, 1, __ATOMIC_RELAXED))
        __atomic_add_fetch(&ray_cancelling, 1, __ATOMIC_RELAXED);
}

static void finished(const Group *group) {
    if (group->cancelled) __atomic_sub_fetch(&ray_cancelling, 1, __ATOMIC_RELAXED);
}

/* The threads that can still do something: not those waiting for tasks. */
int ray_running = 1;

/* Cooperative: checked by input and output operations. */
bool ray_cancelled(void) {
    for (Group *g = current; g; g = g->parent)
        if (__atomic_load_n(&g->cancelled, __ATOMIC_RELAXED)) return true;
    return false;
}

/* Cancellation of a task that only computes: as after a panic, what its frames
 * own is released and the task is left. */
void ray_checkpoint(void) {
    if (!abandon_to || ray_shielded || !ray_cancelled()) return;
    ray_unwind(abandon_mark);
    longjmp(*abandon_to, 1);
}

/* What generated code calls, with a convention that saves the caller from
 * spilling around it. */
__attribute__((preserve_most)) void ray_checkpoint_cold(void) { ray_checkpoint(); }

static int64_t parallel_limit(int64_t fallback) {
    const char *value = getenv("RAY_PARALLEL_LIMIT");
    if (!value || !*value) return fallback;
    long long parsed = strtoll(value, 0, 10);
    if (parsed < 1) return 1;
    return parsed < fallback ? parsed : fallback;
}

static void panicked(Group *group) {
    __atomic_store_n(&group->panicked, 1, __ATOMIC_SEQ_CST);
    cancel(group);
}

static void *worker(void *argument) {
    Pool *pool = argument;
    Group *outer = current;
    current = pool->group;
    for (;;) {
        int64_t i = __atomic_fetch_add(&pool->next, 1, __ATOMIC_RELAXED);
        if (i >= pool->count) break;
        Task *task = &pool->tasks[i];
        ray_guard_stack();
        jmp_buf back, stop, *recovery = ray_recovery, *outer_stop = abandon_to;
        RayFrame *mark = abandon_mark;
        int shield = ray_shielded;
        abandon_to = &stop;
        abandon_mark = ray_frames;
        ray_shielded = task->group->shield;
        if (task->group->recovers && setjmp(back)) {
            panicked(task->group);
        } else if (setjmp(stop)) {
            __atomic_store_n(&task->group->abandoned, 1, __ATOMIC_RELAXED);
        } else {
            if (task->group->recovers) ray_recovery = &back;
            if (task->run(task->env)) {
                int64_t expected = -1;
                __atomic_compare_exchange_n(&task->group->first_failure, &expected, task->index, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
                cancel(task->group);
            }
        }
        ray_recovery = recovery;
        abandon_to = outer_stop;
        abandon_mark = mark;
        ray_shielded = shield;
    }
    current = outer;
    __atomic_sub_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
    return 0;
}

/* Returns the index of the first task that failed, or -1. */
int64_t ray_parallel(int64_t count, int64_t (**runs)(Val *), Val **envs) {
    ray_start_threads();
    Group group = { .parent = current, .first_failure = -1, .recovers = ray_recovery != 0, .shield = ray_shielded };
    Task *tasks = ray_alloc((size_t)count * sizeof *tasks);
    for (int64_t i = 0; i < count; i++) tasks[i] = (Task){ &group, runs[i], envs[i], i };
    Pool pool = { &group, tasks, count, 0 };
    int64_t limit = parallel_limit(32);
    int64_t wanted = count < limit ? count : limit;
    if (wanted < 1) wanted = 1;
    pthread_t *threads = ray_alloc((size_t)wanted * sizeof *threads);
    int64_t started = 0;
    for (int64_t i = 0; i < wanted; i++) {
        __atomic_add_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
        if (pthread_create(&threads[i], 0, worker, &pool) == 0) {
            started++;
        } else {
            __atomic_sub_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
            break;
        }
    }
    // The current thread waits and must not count as runnable meanwhile.
    __atomic_sub_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
    if (!started) {
        __atomic_add_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
        worker(&pool);
    }
    for (int64_t i = 0; i < started; i++) pthread_join(threads[i], 0);
    __atomic_add_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
    ray_free(threads);
    ray_free(tasks);
    finished(&group);
    if (group.panicked) ray_panic("a task of this block panicked", "");
    /* -2: cancelled from outside, so there are no results to use. The caller
     * releases what there is and reaches its own checkpoint. */
    return group.first_failure < 0 && group.abandoned ? -2 : group.first_failure;
}

/* `parallelMap`: workers take the next index until none is left. */
#define WORKERS 32

typedef struct {
    Group group;
    const List *items;
    Val *results;
    Val closure;
    const RayType *item, *failure;
    int64_t fallible;
    int64_t next;
    Val error;
} Map_;

static void *work(void *argument) {
    Map_ *m = argument;
    ray_guard_stack();
    Group *outer = current;
    current = &m->group;
    void *code = (void *)(intptr_t)PTR(Record, m->closure)->fields[0];
    jmp_buf back, stop, *recovery = ray_recovery, *outer_stop = abandon_to;
    RayFrame *mark = abandon_mark;
    int shield = ray_shielded;
    abandon_to = &stop;
    abandon_mark = ray_frames;
    ray_shielded = m->group.shield;
    if (m->group.recovers && setjmp(back)) {
        panicked(&m->group);
        goto done;
    }
    if (m->group.recovers) ray_recovery = &back;
    if (setjmp(stop)) {
        __atomic_store_n(&m->group.abandoned, 1, __ATOMIC_RELAXED);
        goto done;
    }
    /* Only its own failure stops the work: a result list must be complete. */
    while (!__atomic_load_n(&m->group.cancelled, __ATOMIC_RELAXED)) {
        int64_t i = __atomic_fetch_add(&m->next, 1, __ATOMIC_RELAXED);
        if (i >= m->items->len) break;
        Val item = m->items->items[i];
        if (ray_heap(m->item->a)) ray_retain(item);
        if (!m->fallible) {
            m->results[i] = ((Val (*)(Val, Val))code)(m->closure, item);
            continue;
        }
        Val error = 0;
        Val result = ((Val (*)(Val, Val, Val *))code)(m->closure, item, &error);
        if (!error) {
            m->results[i] = result;
            continue;
        }
        Val none = 0;
        if (__atomic_compare_exchange_n(&m->error, &none, error, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST))
            cancel(&m->group);
        else
            ray_release(error, m->failure);
    }
done:
    ray_recovery = recovery;
    abandon_to = outer_stop;
    abandon_mark = mark;
    ray_shielded = shield;
    current = outer;
    return 0;
}

Val ray_parallel_map(Val items, Val closure, const RayType *item, const RayType *results,
                      const RayType *failure, int64_t fallible, Val *error) {
    const List *list = PTR(List, items);
    Val out = ray_list_new(list->len);
    PTR(List, out)->len = list->len;
    if (!list->len) return out;
    __builtin_memset(PTR(List, out)->items, 0, (size_t)list->len * sizeof(Val));
    Map_ map = { { .parent = current, .first_failure = -1, .recovers = ray_recovery != 0, .shield = ray_shielded }, list, PTR(List, out)->items, closure, item, failure, fallible, 0, 0 };
    ray_start_threads();
    int64_t limit = parallel_limit(WORKERS);
    pthread_t threads[WORKERS];
    int64_t wanted = list->len < limit ? list->len : limit, started = 0;
    __atomic_add_fetch(&ray_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    while (started < wanted && pthread_create(&threads[started], 0, work, &map) == 0) started++;
    if (!started) work(&map); /* out of threads: do it here */
    for (int64_t i = 0; i < started; i++) pthread_join(threads[i], 0);
    __atomic_sub_fetch(&ray_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    finished(&map.group);
    if (map.group.panicked) ray_panic("a task of this list panicked", "");
    if (!map.error && !map.group.abandoned) return out;
    ray_release(out, results);
    if (!map.error) ray_checkpoint(); /* does not return: this task is cancelled too */
    *error = map.error;
    return 0;
}

/* `parallelChunks`: tasks share no memory, so each works on a copy of its
 * chunk, which goes back when it is done. One copy per worker is reused. */
typedef struct {
    Group group;
    char *data;
    int64_t len, size, count, next;
    Val closure;
    const char *at;
} Chunks;

/* The view the running task of this thread was handed, while nothing else can see it. */
static _Thread_local Text *viewing;

void ray_chunk_keep(void) {
    Text *t = viewing;
    if (!t) return;
    viewing = 0;
    const char *from = ray_data(t);
    memcpy(t->data, from, (size_t)t->len);
    t->data[t->len] = 0;
    t->cursor = 0;
}

void ray_chunk_gone(const Text *t) {
    if (viewing == t) viewing = 0;
}

/* A view of `n` bytes, with room to become a copy of them. */
static Val view_of(int64_t n) {
    size_t room = (size_t)n < sizeof(char *) ? sizeof(char *) : (size_t)n;
    Text *t = ray_alloc(sizeof(Text) + room + 1);
    *t = (Text){ .rc = 1, .len = n, .cursor = RAY_VIEW };
    return (Val)(intptr_t)t;
}

static void *change_chunks(void *argument) {
    Chunks *c = argument;
    ray_guard_stack();
    Group *outer = current;
    current = &c->group;
    void *code = (void *)(intptr_t)PTR(Record, c->closure)->fields[0];
    jmp_buf back, stop, *recovery = ray_recovery, *outer_stop = abandon_to;
    RayFrame *mark = abandon_mark;
    int shield = ray_shielded;
    abandon_to = &stop;
    abandon_mark = ray_frames;
    ray_shielded = c->group.shield;
    /* Volatile: read after a `longjmp` back here. */
    volatile Val chunk = 0;
    if (c->group.recovers && setjmp(back)) {
        panicked(&c->group);
        goto done;
    }
    if (setjmp(stop)) {
        __atomic_store_n(&c->group.abandoned, 1, __ATOMIC_RELAXED);
        goto done;
    }
    if (c->group.recovers) ray_recovery = &back;
    while (!__atomic_load_n(&c->group.cancelled, __ATOMIC_RELAXED)) {
        int64_t i = __atomic_fetch_add(&c->next, 1, __ATOMIC_RELAXED);
        if (i >= c->count) break;
        char *from = c->data + i * c->size;
        int64_t n = c->len - i * c->size < c->size ? c->len - i * c->size : c->size;
        /* The chunk is a view, used again unless the task kept or replaced it. */
        if (!chunk || PTR(Text, chunk)->cursor != RAY_VIEW || PTR(Text, chunk)->len != n ||
            __atomic_load_n(PTR(int64_t, chunk), __ATOMIC_ACQUIRE) != 1) {
            if (chunk) ray_release(chunk, &ray_type_text);
            chunk = view_of(n);
        }
        memcpy(PTR(Text, chunk)->data, &from, sizeof from);
        viewing = PTR(Text, chunk);
        ((Val (*)(Val, Val, Val))code)(c->closure, (Val)(intptr_t)&chunk, i);
        if (__atomic_load_n(PTR(int64_t, chunk), __ATOMIC_ACQUIRE) != 1) ray_chunk_keep();
        viewing = 0;
        if (PTR(Text, chunk)->len != n) ray_panic("a chunk cannot change its length", c->at);
        /* Only when the task was given a copy of its own, or other bytes. */
        char *result = ray_data(PTR(Text, chunk));
        if (result != from) memmove(from, result, (size_t)n);
    }
done:
    if (chunk) ray_release(chunk, &ray_type_text);
    ray_recovery = recovery;
    abandon_to = outer_stop;
    abandon_mark = mark;
    ray_shielded = shield;
    current = outer;
    return 0;
}

Val ray_bytes_parallelChunks(Val slot, int64_t size, Val closure, const char *at) {
    static const RayType type = { K_BYTES, "Bytes", 0, 0, 0, 0 };
    Val *variable = (Val *)(intptr_t)slot;
    if (size <= 0) ray_panic("a chunk has at least one byte", at);
    int64_t len = PTR(Text, *variable)->len;
    if (!len) return 0;
    ray_unique(variable, &type);
    ray_start_threads();
    Chunks chunks = { { .parent = current, .first_failure = -1, .recovers = ray_recovery != 0, .shield = ray_shielded },
                      ray_data(PTR(Text, *variable)), len, size, len / size + (len % size != 0), 0, closure, at };
    int64_t limit = parallel_limit(WORKERS);
    pthread_t threads[WORKERS];
    int64_t wanted = chunks.count < limit ? chunks.count : limit, started = 0;
    __atomic_add_fetch(&ray_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    while (started < wanted && pthread_create(&threads[started], 0, change_chunks, &chunks) == 0) started++;
    if (!started) change_chunks(&chunks); /* out of threads: do it here */
    for (int64_t i = 0; i < started; i++) pthread_join(threads[i], 0);
    __atomic_sub_fetch(&ray_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    finished(&chunks.group);
    if (chunks.group.panicked) ray_panic("a task of this buffer panicked", at);
    if (chunks.group.abandoned) ray_checkpoint(); /* does not return: this task is cancelled too */
    return 0;
}
