/* `parallel`: one thread per task; the first failure cancels the rest. */
#include <pthread.h>
#include "rose.h"

typedef struct Group {
    struct Group *parent;
    int cancelled;
    int64_t first_failure;
} Group;

typedef struct {
    Group *group;
    int64_t (*run)(Val *);
    Val *env;
    int64_t index;
} Task;

static _Thread_local Group *current;

/* Cooperative: checked by input and output operations. */
bool rose_cancelled(void) {
    for (Group *g = current; g; g = g->parent)
        if (__atomic_load_n(&g->cancelled, __ATOMIC_RELAXED)) return true;
    return false;
}

static void *start(void *argument) {
    Task *task = argument;
    rose_guard_stack();
    Group *outer = current;
    current = task->group;
    if (task->run(task->env)) {
        int64_t expected = -1;
        __atomic_compare_exchange_n(&task->group->first_failure, &expected, task->index, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
        __atomic_store_n(&task->group->cancelled, 1, __ATOMIC_RELAXED);
    }
    current = outer;
    return 0;
}

/* Returns the index of the first task that failed, or -1. */
int64_t rose_parallel(int64_t count, int64_t (**runs)(Val *), Val **envs) {
    rose_start_threads();
    Group group = { current, 0, -1 };
    pthread_t *threads = rose_alloc((size_t)count * sizeof *threads);
    Task *tasks = rose_alloc((size_t)count * sizeof *tasks);
    bool *started = rose_alloc((size_t)count);
    for (int64_t i = 0; i < count; i++) {
        tasks[i] = (Task){ &group, runs[i], envs[i], i };
        started[i] = pthread_create(&threads[i], 0, start, &tasks[i]) == 0;
        if (!started[i]) start(&tasks[i]); /* out of threads: run it here */
    }
    for (int64_t i = 0; i < count; i++)
        if (started[i]) pthread_join(threads[i], 0);
    rose_free(started);
    rose_free(tasks);
    rose_free(threads);
    return group.first_failure;
}

/* `parallelMap`: workers take the next index until none is left. */
#define WORKERS 32

typedef struct {
    Group group;
    const List *items;
    Val *results;
    Val closure;
    const RoseType *item, *failure;
    int64_t fallible;
    int64_t next;
    Val error;
} Map_;

static void *work(void *argument) {
    Map_ *m = argument;
    rose_guard_stack();
    Group *outer = current;
    current = &m->group;
    void *code = (void *)(intptr_t)PTR(Record, m->closure)->fields[0];
    /* Only its own failure stops the work: a result list must be complete. */
    while (!__atomic_load_n(&m->group.cancelled, __ATOMIC_RELAXED)) {
        int64_t i = __atomic_fetch_add(&m->next, 1, __ATOMIC_RELAXED);
        if (i >= m->items->len) break;
        Val item = m->items->items[i];
        if (rose_heap(m->item->a)) rose_retain(item);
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
            rose_release(error, m->failure);
    }
    current = outer;
    return 0;
}

Val rose_parallel_map(Val items, Val closure, const RoseType *item, const RoseType *results,
                      const RoseType *failure, int64_t fallible, Val *error) {
    const List *list = PTR(List, items);
    Val out = rose_list_new(list->len);
    PTR(List, out)->len = list->len;
    if (!list->len) return out;
    __builtin_memset(PTR(List, out)->items, 0, (size_t)list->len * sizeof(Val));
    Map_ map = { { current, 0, -1 }, list, PTR(List, out)->items, closure, item, failure, fallible, 0, 0 };
    rose_start_threads();
    pthread_t threads[WORKERS];
    int64_t wanted = list->len < WORKERS ? list->len : WORKERS, started = 0;
    while (started < wanted && pthread_create(&threads[started], 0, work, &map) == 0) started++;
    if (!started) work(&map); /* out of threads: do it here */
    for (int64_t i = 0; i < started; i++) pthread_join(threads[i], 0);
    if (!map.error) return out;
    rose_release(out, results);
    *error = map.error;
    return 0;
}
