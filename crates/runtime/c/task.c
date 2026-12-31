/* `parallel`: one task at a time per worker; the first failure cancels the rest. */
#include <pthread.h>
#include <stdlib.h>
#include "ray.h"

typedef struct Group {
    struct Group *parent;
    int cancelled;
    int64_t first_failure;
    /* Whoever waits can survive a panic, so the tasks must too. */
    bool recovers;
    int panicked;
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

/* The threads that can still do something: not those waiting for tasks. */
int ray_running = 1;

/* Cooperative: checked by input and output operations. */
bool ray_cancelled(void) {
    for (Group *g = current; g; g = g->parent)
        if (__atomic_load_n(&g->cancelled, __ATOMIC_RELAXED)) return true;
    return false;
}

static int64_t parallel_limit(int64_t fallback) {
    const char *value = getenv("RAY_PARALLEL_LIMIT");
    if (!value || !*value) return fallback;
    long long parsed = strtoll(value, 0, 10);
    if (parsed < 1) return 1;
    return parsed < fallback ? parsed : fallback;
}

static void panicked(Group *group) {
    __atomic_store_n(&group->panicked, 1, __ATOMIC_SEQ_CST);
    __atomic_store_n(&group->cancelled, 1, __ATOMIC_RELAXED);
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
        jmp_buf back, *recovery = ray_recovery;
        if (task->group->recovers && setjmp(back)) {
            panicked(task->group);
        } else {
            if (task->group->recovers) ray_recovery = &back;
            if (task->run(task->env)) {
                int64_t expected = -1;
                __atomic_compare_exchange_n(&task->group->first_failure, &expected, task->index, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
                __atomic_store_n(&task->group->cancelled, 1, __ATOMIC_RELAXED);
            }
        }
        ray_recovery = recovery;
    }
    current = outer;
    __atomic_sub_fetch(&ray_running, 1, __ATOMIC_SEQ_CST);
    return 0;
}

/* Returns the index of the first task that failed, or -1. */
int64_t ray_parallel(int64_t count, int64_t (**runs)(Val *), Val **envs) {
    ray_start_threads();
    Group group = { .parent = current, .first_failure = -1, .recovers = ray_recovery != 0 };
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
    if (group.panicked) ray_panic("a task of this block panicked", "");
    return group.first_failure;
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
    jmp_buf back, *recovery = ray_recovery;
    if (m->group.recovers) {
        if (setjmp(back)) {
            panicked(&m->group);
            ray_recovery = recovery;
            current = outer;
            return 0;
        }
        ray_recovery = &back;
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
            __atomic_store_n(&m->group.cancelled, 1, __ATOMIC_RELAXED);
        else
            ray_release(error, m->failure);
    }
    ray_recovery = recovery;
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
    Map_ map = { { .parent = current, .first_failure = -1, .recovers = ray_recovery != 0 }, list, PTR(List, out)->items, closure, item, failure, fallible, 0, 0 };
    ray_start_threads();
    int64_t limit = parallel_limit(WORKERS);
    pthread_t threads[WORKERS];
    int64_t wanted = list->len < limit ? list->len : limit, started = 0;
    __atomic_add_fetch(&ray_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    while (started < wanted && pthread_create(&threads[started], 0, work, &map) == 0) started++;
    if (!started) work(&map); /* out of threads: do it here */
    for (int64_t i = 0; i < started; i++) pthread_join(threads[i], 0);
    __atomic_sub_fetch(&ray_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    if (map.group.panicked) ray_panic("a task of this list panicked", "");
    if (!map.error) return out;
    ray_release(out, results);
    *error = map.error;
    return 0;
}
