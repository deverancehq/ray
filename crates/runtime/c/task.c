/* `parallel`: one thread per task; the first failure cancels the rest. */
#include <pthread.h>
#include "rose.h"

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

static _Thread_local Group *current;

/* The threads that can still do something: not those waiting for tasks. */
int rose_running = 1;

/* Cooperative: checked by input and output operations. */
bool rose_cancelled(void) {
    for (Group *g = current; g; g = g->parent)
        if (__atomic_load_n(&g->cancelled, __ATOMIC_RELAXED)) return true;
    return false;
}

static void panicked(Group *group) {
    __atomic_store_n(&group->panicked, 1, __ATOMIC_SEQ_CST);
    __atomic_store_n(&group->cancelled, 1, __ATOMIC_RELAXED);
}

static void *start(void *argument) {
    Task *task = argument;
    rose_guard_stack();
    Group *outer = current;
    current = task->group;
    jmp_buf back, *recovery = rose_recovery;
    if (task->group->recovers && setjmp(back)) {
        panicked(task->group);
    } else {
        if (task->group->recovers) rose_recovery = &back;
        if (task->run(task->env)) {
            int64_t expected = -1;
            __atomic_compare_exchange_n(&task->group->first_failure, &expected, task->index, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
            __atomic_store_n(&task->group->cancelled, 1, __ATOMIC_RELAXED);
        }
    }
    rose_recovery = recovery;
    current = outer;
    __atomic_sub_fetch(&rose_running, 1, __ATOMIC_SEQ_CST);
    return 0;
}

/* Returns the index of the first task that failed, or -1. */
int64_t rose_parallel(int64_t count, int64_t (**runs)(Val *), Val **envs) {
    rose_start_threads();
    Group group = { .parent = current, .first_failure = -1, .recovers = rose_recovery != 0 };
    pthread_t *threads = rose_alloc((size_t)count * sizeof *threads);
    Task *tasks = rose_alloc((size_t)count * sizeof *tasks);
    bool *started = rose_alloc((size_t)count);
    for (int64_t i = 0; i < count; i++) {
        tasks[i] = (Task){ &group, runs[i], envs[i], i };
        __atomic_add_fetch(&rose_running, 1, __ATOMIC_SEQ_CST);
        started[i] = pthread_create(&threads[i], 0, start, &tasks[i]) == 0;
        if (!started[i]) start(&tasks[i]); /* out of threads: run it here */
    }
    __atomic_sub_fetch(&rose_running, 1, __ATOMIC_SEQ_CST);
    for (int64_t i = 0; i < count; i++)
        if (started[i]) pthread_join(threads[i], 0);
    __atomic_add_fetch(&rose_running, 1, __ATOMIC_SEQ_CST);
    rose_free(started);
    rose_free(tasks);
    rose_free(threads);
    if (group.panicked) rose_panic("a task of this block panicked", "");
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
    jmp_buf back, *recovery = rose_recovery;
    if (m->group.recovers) {
        if (setjmp(back)) {
            panicked(&m->group);
            rose_recovery = recovery;
            current = outer;
            return 0;
        }
        rose_recovery = &back;
    }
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
    rose_recovery = recovery;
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
    Map_ map = { { .parent = current, .first_failure = -1, .recovers = rose_recovery != 0 }, list, PTR(List, out)->items, closure, item, failure, fallible, 0, 0 };
    rose_start_threads();
    pthread_t threads[WORKERS];
    int64_t wanted = list->len < WORKERS ? list->len : WORKERS, started = 0;
    __atomic_add_fetch(&rose_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    while (started < wanted && pthread_create(&threads[started], 0, work, &map) == 0) started++;
    if (!started) work(&map); /* out of threads: do it here */
    for (int64_t i = 0; i < started; i++) pthread_join(threads[i], 0);
    __atomic_sub_fetch(&rose_running, (int)wanted - 1, __ATOMIC_SEQ_CST);
    if (map.group.panicked) rose_panic("a task of this list panicked", "");
    if (!map.error) return out;
    rose_release(out, results);
    *error = map.error;
    return 0;
}
