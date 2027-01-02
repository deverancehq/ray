/* A mutable cell. It belongs to one thread, so reading and replacing need no
 * lock; the checker keeps handles and functions out of it, so it has no cycles. */
#include "ray.h"

typedef struct {
    Handle handle;
    Val value;
    const RayType *type;
    const void *owner;
} State;

/* Its address tells threads apart while they live. */
static _Thread_local char here;

static void destroy(Handle *handle) {
    State *s = (State *)handle;
    ray_release(s->value, s->type);
}

static State *owned(Val state) {
    State *s = PTR(State, state);
    if (s->owner != &here) ray_panic("a State was used from a task other than the one that made it", "");
    return s;
}

Val ray_state_of(Val value, const RayType *type) {
    State *s = ray_alloc(sizeof *s);
    if (ray_heap(type)) ray_retain(value);
    *s = (State){ { 1, destroy, -1 }, value, type, &here };
    return VAL(s);
}

Val ray_state_get(Val state, const RayType *state_type) {
    (void)state_type;
    State *s = owned(state);
    if (ray_heap(s->type)) ray_retain(s->value);
    return s->value;
}

void ray_state_set(Val state, Val value, const RayType *state_type, const RayType *type) {
    (void)state_type;
    State *s = owned(state);
    if (ray_heap(type)) ray_retain(value);
    Val old = s->value;
    s->value = value;
    ray_release(old, s->type);
}
