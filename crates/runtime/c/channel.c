/* A bounded queue between tasks. Waiting is woken by the other side, and
 * checked from time to time for the cancellation of the task's group. */
#include <errno.h>
#include <pthread.h>
#include <time.h>
#include "rose.h"

typedef struct {
    Handle handle;
    pthread_mutex_t lock;
    pthread_cond_t changed;
    Val *items;
    int64_t head, len, capacity;
    const RoseType *type; /* of the items, known once one is sent */
    bool closed;
} Queue;

static void destroy(Handle *handle) {
    Queue *q = (Queue *)handle;
    for (int64_t i = 0; i < q->len; i++) rose_release(q->items[(q->head + i) % q->capacity], q->type);
    pthread_mutex_destroy(&q->lock);
    pthread_cond_destroy(&q->changed);
    rose_free(q->items);
}

Val rose_channels_channel(int64_t capacity, const RoseType *capacity_type) {
    (void)capacity_type;
    if (capacity < 1 || capacity > 1 << 24) rose_panic("a channel holds between 1 and 16777216 values", "");
    Queue *q = rose_alloc(sizeof *q);
    q->handle = (Handle){ 1, destroy, -1 };
    q->capacity = capacity;
    q->items = rose_alloc((size_t)capacity * sizeof(Val));
    pthread_mutex_init(&q->lock, 0);
    pthread_cond_init(&q->changed, 0);
    return VAL(q);
}

/* How many threads are waiting on a channel, and how often one moved. */
static int blocked;
static uint64_t moves;

/* False when the task was cancelled. The lock is held. `stuck` counts the turns
 * in a row in which every thread that runs was waiting and nothing moved. */
static bool waited(Queue *q, int *stuck, uint64_t *seen) {
    if (rose_cancelled()) return false;
    int waiting = __atomic_add_fetch(&blocked, 1, __ATOMIC_SEQ_CST);
    uint64_t now = __atomic_load_n(&moves, __ATOMIC_SEQ_CST);
    *stuck = waiting >= __atomic_load_n(&rose_running, __ATOMIC_SEQ_CST) && now == *seen ? *stuck + 1 : 0;
    *seen = now;
    if (*stuck > 25) {
        pthread_mutex_unlock(&q->lock);
        __atomic_sub_fetch(&blocked, 1, __ATOMIC_SEQ_CST);
        rose_panic("the channel would wait forever: every task is waiting", "");
    }
    struct timespec until;
    clock_gettime(CLOCK_REALTIME, &until);
    until.tv_nsec += 20 * 1000 * 1000;
    if (until.tv_nsec >= 1000000000) { until.tv_sec++; until.tv_nsec -= 1000000000; }
    pthread_cond_timedwait(&q->changed, &q->lock, &until);
    __atomic_sub_fetch(&blocked, 1, __ATOMIC_SEQ_CST);
    return true;
}

static void moved(Queue *q) {
    __atomic_add_fetch(&moves, 1, __ATOMIC_SEQ_CST);
    pthread_cond_broadcast(&q->changed);
}

void rose_channels_send(Val queue, Val value, const RoseType *queue_type, const RoseType *type) {
    (void)queue_type;
    Queue *q = PTR(Queue, queue);
    pthread_mutex_lock(&q->lock);
    int stuck = 0;
    uint64_t seen = 0;
    while (!q->closed && q->len == q->capacity) {
        if (!waited(q, &stuck, &seen)) {
            pthread_mutex_unlock(&q->lock);
            return;
        }
    }
    if (q->closed) {
        pthread_mutex_unlock(&q->lock);
        rose_panic("sent on a closed channel", "");
    }
    if (rose_heap(type)) rose_retain(value);
    q->type = type;
    q->items[(q->head + q->len++) % q->capacity] = value;
    moved(q);
    pthread_mutex_unlock(&q->lock);
}

Val rose_channels_receive(Val queue, const RoseType *queue_type) {
    (void)queue_type;
    Queue *q = PTR(Queue, queue);
    Val out = 0;
    pthread_mutex_lock(&q->lock);
    int stuck = 0;
    uint64_t seen = 0;
    while (!q->len && !q->closed && waited(q, &stuck, &seen)) {}
    if (q->len) {
        out = rose_box(q->items[q->head]); /* the queue's reference moves */
        q->head = (q->head + 1) % q->capacity;
        q->len--;
        moved(q);
    }
    pthread_mutex_unlock(&q->lock);
    return out;
}

void rose_channels_close(Val queue, const RoseType *queue_type) {
    (void)queue_type;
    Queue *q = PTR(Queue, queue);
    pthread_mutex_lock(&q->lock);
    q->closed = true;
    moved(q);
    pthread_mutex_unlock(&q->lock);
}
