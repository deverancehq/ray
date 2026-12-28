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
    rose_threaded = true;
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
