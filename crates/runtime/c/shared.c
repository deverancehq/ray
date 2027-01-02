/* The `memory` library and descriptor passing of `network`, both Linux only.
 *
 * No permission guards them, so neither may reach anything else: a program can
 * get a descriptor only from `create`, from a peer it may talk to or from C with
 * `ffi`, and can only map it, copy it, send it on or close it. Linux gives
 * removable seals to `memfd` alone, and only files without a name are copied, so
 * neither reads a file of the system. */
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
#include "ray.h"

#ifdef __linux__
#include <linux/magic.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/vfs.h>

#define SIZE_LIMIT ((int64_t)1 << 40)
#define RECEIVE_LIMIT (16 << 20)
/* What Linux allows in one message (SCM_MAX_FD). */
#define DESCRIPTORS_LIMIT 253

typedef struct {
    Handle handle;
    /* Keeps a descriptor from being closed, and its number reused, while sent. */
    pthread_mutex_t lock;
} Descriptor;

typedef struct {
    Handle handle; /* `descriptor` is of the memory, -1 once closed */
    pthread_rwlock_t lock; /* so that no task unmaps what another one copies */
    char *data;
    int64_t size;
    bool writable;
} Region;

static void close_descriptor(Descriptor *d) {
    pthread_mutex_lock(&d->lock);
    if (d->handle.descriptor >= 0) close((int)d->handle.descriptor);
    d->handle.descriptor = -1;
    pthread_mutex_unlock(&d->lock);
}

static void release_descriptor(Handle *h) {
    close_descriptor((Descriptor *)h);
    pthread_mutex_destroy(&((Descriptor *)h)->lock);
}

bool ray_descriptor_close(Val handle) {
    if (PTR(Handle, handle)->close != release_descriptor) return false;
    close_descriptor(PTR(Descriptor, handle));
    return true;
}

/* Owns `fd` from here on. */
static Val wrap_descriptor(int fd) {
    Descriptor *d = ray_alloc(sizeof *d);
    d->handle = (Handle){ 1, release_descriptor, fd };
    pthread_mutex_init(&d->lock, 0);
    return VAL(d);
}

/* A copy of the descriptor in `value`, for the caller to close; -1 if closed. */
static int duplicate(Val value) {
    Descriptor *d = PTR(Descriptor, value);
    pthread_mutex_lock(&d->lock);
    int fd = d->handle.descriptor < 0 ? -1 : fcntl((int)d->handle.descriptor, F_DUPFD_CLOEXEC, 3);
    pthread_mutex_unlock(&d->lock);
    return fd;
}

static void unmap(Region *r) {
    pthread_rwlock_wrlock(&r->lock);
    if (r->data) {
        munmap(r->data, (size_t)r->size);
        close((int)r->handle.descriptor);
        r->data = 0;
        r->handle.descriptor = -1;
    }
    pthread_rwlock_unlock(&r->lock);
}

static void release_region(Handle *h) {
    unmap((Region *)h);
    pthread_rwlock_destroy(&((Region *)h)->lock);
}

/* Maps `fd`, whose size is sealed, and owns it from here on. */
static Val region(int fd, int64_t size, Val *error) {
    bool writable = true;
    void *data = mmap(0, (size_t)size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (data == MAP_FAILED && (errno == EACCES || errno == EPERM)) {
        writable = false;
        data = mmap(0, (size_t)size, PROT_READ, MAP_SHARED, fd, 0);
    }
    if (data == MAP_FAILED) {
        int failed = errno;
        close(fd);
        return ray_error(strerror(failed), error);
    }
    Region *r = ray_alloc(sizeof *r);
    r->handle = (Handle){ 1, release_region, fd };
    r->data = data;
    r->size = size;
    r->writable = writable;
    pthread_rwlock_init(&r->lock, 0);
    return VAL(r);
}

Val ray_memory_create(int64_t size, Val *error) {
    if (size < 1 || size > SIZE_LIMIT) return ray_error("the size must be between 1 byte and 1 TiB", error);
    int fd = memfd_create("ray", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (fd < 0) return ray_error(strerror(errno), error);
    if (ftruncate(fd, size) || fcntl(fd, F_ADD_SEALS, F_SEAL_SHRINK)) {
        int failed = errno;
        close(fd);
        return ray_error(strerror(failed), error);
    }
    return region(fd, size, error);
}

Val ray_memory_map(Val descriptor, Val *error) {
    int fd = duplicate(descriptor);
    if (fd < 0) return ray_error("the descriptor is closed", error);
    /* Touching a page past the end of a file is SIGBUS, so the size must not
     * be able to shrink. The seal comes before `fstat` reads the size. */
    int seals = fcntl(fd, F_GET_SEALS);
    struct stat info;
    struct statfs system;
    const char *why = 0;
    if (seals < 0) why = "not shared memory: only a `memfd` can be mapped";
    else if (!(seals & F_SEAL_SHRINK) && fcntl(fd, F_ADD_SEALS, F_SEAL_SHRINK))
        why = "the other side could shrink it: its size is not sealed and cannot be";
    else if (fstat(fd, &info) || fstatfs(fd, &system)) why = "could not read its size";
    /* A huge page that cannot be had is also SIGBUS, whatever the size. */
    else if (system.f_type == HUGETLBFS_MAGIC) why = "huge pages are not supported";
    else if (info.st_size < 1 || info.st_size > SIZE_LIMIT) why = "the size must be between 1 byte and 1 TiB";
    if (why) {
        close(fd);
        return ray_error(why, error);
    }
    return region(fd, info.st_size, error);
}

Val ray_memory_descriptor(Val memory, Val *error) {
    Region *r = PTR(Region, memory);
    pthread_rwlock_rdlock(&r->lock);
    int fd = r->data ? fcntl((int)r->handle.descriptor, F_DUPFD_CLOEXEC, 3) : -1;
    const char *why = !r->data ? "the shared memory is closed" : fd < 0 ? strerror(errno) : 0;
    pthread_rwlock_unlock(&r->lock);
    return why ? ray_error(why, error) : wrap_descriptor(fd);
}

/* A descriptor the program opened through C, which `ffi` already lets it use. */
Val ray_ffi_descriptor(int64_t number, Val *error) {
    int fd = number >= 0 && number <= INT32_MAX ? fcntl((int)number, F_DUPFD_CLOEXEC, 3) : -1;
    return fd < 0 ? ray_error("not an open descriptor", error) : wrap_descriptor(fd);
}

/* For what cannot be mapped because its size cannot be sealed: a copy never
 * faults. Only memory without a name qualifies, so this reads no file. */
Val ray_memory_copy(Val descriptor, int64_t limit, Val *error) {
    int fd = duplicate(descriptor);
    if (fd < 0) return ray_error("the descriptor is closed", error);
    struct stat info;
    struct statfs system;
    const char *why = 0;
    if (fstat(fd, &info) || fstatfs(fd, &system)) why = "could not read its size";
    else if (!S_ISREG(info.st_mode) || system.f_type != TMPFS_MAGIC || info.st_nlink)
        why = "not memory without a name: only a `memfd` or an unlinked file can be copied";
    else if (limit < 0 || info.st_size > limit) why = "it is larger than the limit";
    Text *out = 0;
    if (!why) {
        out = ray_alloc(sizeof(Text) + (size_t)info.st_size + 1);
        *out = (Text){ 1, info.st_size, -1, 0 };
        out->data[info.st_size] = 0;
        for (int64_t done = 0; done < info.st_size && !why;) {
            ssize_t got = pread(fd, out->data + done, (size_t)(info.st_size - done), done);
            if (got > 0) done += got;
            else if (got == 0 || errno != EINTR) why = "it changed while it was read";
        }
    }
    close(fd);
    if (why) {
        ray_free(out);
        return ray_error(why, error);
    }
    return VAL(out);
}

/* The size and the access do not change after `region`, also once closed. */
int64_t ray_memory_size(Val memory) { return PTR(Region, memory)->size; }
int64_t ray_memory_writable(Val memory) { return PTR(Region, memory)->writable; }

Val ray_memory_read(Val memory, int64_t from, int64_t to, const char *at) {
    Region *r = PTR(Region, memory);
    if (from < 0 || to < from || to > r->size) ray_panic("offset out of range", at);
    /* Allocated before the lock, which a panic would not give back. */
    Text *out = ray_alloc(sizeof(Text) + (size_t)(to - from) + 1);
    *out = (Text){ 1, to - from, -1, 0 };
    out->data[to - from] = 0;
    pthread_rwlock_rdlock(&r->lock);
    bool open = r->data;
    if (open) memcpy(out->data, r->data + from, (size_t)(to - from));
    pthread_rwlock_unlock(&r->lock);
    if (!open) {
        ray_free(out);
        ray_panic("the shared memory is closed", at);
    }
    return VAL(out);
}

Val ray_memory_write(Val memory, int64_t offset, Val data, const char *at) {
    Region *r = PTR(Region, memory);
    const Text *bytes = PTR(Text, data);
    if (offset < 0 || offset > r->size - bytes->len) ray_panic("offset out of range", at);
    if (!r->writable) ray_panic("the shared memory is read-only", at);
    pthread_rwlock_rdlock(&r->lock);
    bool open = r->data;
    if (open) memcpy(r->data + offset, ray_data(bytes), (size_t)bytes->len);
    pthread_rwlock_unlock(&r->lock);
    if (!open) ray_panic("the shared memory is closed", at);
    return 0;
}

Val ray_memory_close(Val memory) {
    unmap(PTR(Region, memory));
    return 0;
}

Val ray_network_sendWithDescriptors(Val connection, Val data, Val descriptors, Val *error) {
    const char *why = 0;
    int socket = ray_network_unix(connection, false, &why);
    if (socket < 0) return ray_error(why, error);
    const List *list = PTR(List, descriptors);
    const Text *bytes = PTR(Text, data);
    if (list->len > DESCRIPTORS_LIMIT) return ray_error("at most 253 descriptors pass at once", error);
    if (list->len && !bytes->len) return ray_error("descriptors need at least one byte of data", error);
    int fds[DESCRIPTORS_LIMIT];
    int count = 0;
    for (; count < list->len; count++)
        if ((fds[count] = duplicate(list->items[count])) < 0) {
            why = "a descriptor is closed, or no more can be opened";
            break;
        }
    union {
        struct cmsghdr align;
        char space[CMSG_SPACE(sizeof fds)];
    } control;
    memset(&control, 0, sizeof control);
    struct iovec part = { (void *)ray_data(bytes), (size_t)bytes->len };
    struct msghdr message = { .msg_iov = &part, .msg_iovlen = 1 };
    if (count) {
        message.msg_control = control.space;
        message.msg_controllen = CMSG_SPACE((size_t)count * sizeof(int));
        struct cmsghdr *header = CMSG_FIRSTHDR(&message);
        header->cmsg_level = SOL_SOCKET;
        header->cmsg_type = SCM_RIGHTS;
        header->cmsg_len = CMSG_LEN((size_t)count * sizeof(int));
        memcpy(CMSG_DATA(header), fds, (size_t)count * sizeof(int));
    }
    while (!why && part.iov_len) {
        if (ray_cancelled()) why = "cancelled: another task failed";
        else {
            ssize_t sent = sendmsg(socket, &message, MSG_NOSIGNAL);
            if (sent <= 0) why = "could not send";
            else {
                part.iov_base = (char *)part.iov_base + sent;
                part.iov_len -= (size_t)sent;
                /* They went with the first bytes. */
                message.msg_control = 0;
                message.msg_controllen = 0;
            }
        }
    }
    while (count) close(fds[--count]);
    return why ? ray_error(why, error) : 0;
}

/* `Message { data, descriptors }` */
Val ray_network_receiveWithDescriptors(Val connection, int64_t limit, Val *error) {
    if (limit < 1 || limit > RECEIVE_LIMIT) return ray_error("the limit must be between 1 and 16 MiB", error);
    const char *why = 0;
    int socket = ray_network_unix(connection, true, &why);
    if (socket < 0) return ray_error(why, error);
    char *data = ray_alloc((size_t)limit);
    union {
        struct cmsghdr align;
        char space[CMSG_SPACE(DESCRIPTORS_LIMIT * sizeof(int))];
    } control;
    struct iovec part = { data, (size_t)limit };
    struct msghdr message = { .msg_iov = &part, .msg_iovlen = 1, .msg_control = control.space,
                              .msg_controllen = sizeof control.space };
    ssize_t n = recvmsg(socket, &message, MSG_CMSG_CLOEXEC);
    int failed = errno;
    Val descriptors = ray_list_new(0);
    for (struct cmsghdr *header = n < 0 ? 0 : CMSG_FIRSTHDR(&message); header; header = CMSG_NXTHDR(&message, header)) {
        if (header->cmsg_level != SOL_SOCKET || header->cmsg_type != SCM_RIGHTS) continue;
        for (size_t i = 0; i < (header->cmsg_len - CMSG_LEN(0)) / sizeof(int); i++) {
            int fd;
            memcpy(&fd, CMSG_DATA(header) + i * sizeof(int), sizeof fd);
            ray_list_push(descriptors, wrap_descriptor(fd));
        }
    }
    /* `closed` while waiting reads as the end of the stream. */
    if (n == 0 && ray_network_unix(connection, false, &why) < 0) n = -1;
    else if (n < 0) why = failed == EAGAIN ? "timed out" : "could not receive";
    else if (message.msg_flags & MSG_CTRUNC) why = "not every descriptor could be received";
    if (why) {
        static const RayType handle = { K_HANDLE, "network.Descriptor", 0, 0, 0, 0, 0 };
        static const RayType list = { K_LIST, "List<network.Descriptor>", &handle, 0, 0, 0, 0 };
        ray_release(descriptors, &list);
        ray_free(data);
        return ray_error(why, error);
    }
    Val out = ray_record(2);
    PTR(Record, out)->fields[0] = ray_text(data, n);
    PTR(Record, out)->fields[1] = descriptors;
    ray_free(data);
    return out;
}

#else

#define UNSUPPORTED "shared memory and descriptor passing need Linux"

bool ray_descriptor_close(Val handle) { return (void)handle, false; }
Val ray_memory_create(int64_t size, Val *error) { return (void)size, ray_error(UNSUPPORTED, error); }
Val ray_memory_map(Val d, Val *error) { return (void)d, ray_error(UNSUPPORTED, error); }
Val ray_ffi_descriptor(int64_t n, Val *error) { return (void)n, ray_error(UNSUPPORTED, error); }
Val ray_memory_copy(Val d, int64_t limit, Val *error) { return ray_error(UNSUPPORTED, error); }
/* Nothing makes a `SharedMemory` here, so these are never called. */
Val ray_memory_descriptor(Val m, Val *error) { return (void)m, ray_error(UNSUPPORTED, error); }
int64_t ray_memory_size(Val m) { return (void)m, 0; }
int64_t ray_memory_writable(Val m) { return (void)m, 0; }
Val ray_memory_read(Val m, int64_t from, int64_t to, const char *at) { ray_panic(UNSUPPORTED, at); }
Val ray_memory_write(Val m, int64_t offset, Val data, const char *at) { ray_panic(UNSUPPORTED, at); }
Val ray_memory_close(Val m) { return (void)m, 0; }
Val ray_network_sendWithDescriptors(Val c, Val data, Val d, Val *error) { return ray_error(UNSUPPORTED, error); }
Val ray_network_receiveWithDescriptors(Val c, int64_t limit, Val *error) { return ray_error(UNSUPPORTED, error); }

#endif
