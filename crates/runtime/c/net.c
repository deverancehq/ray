/* The `net` library: TCP clients. */
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
#include "rose.h"

#define RECEIVE_LIMIT (16 << 20)

static Val failure(const char *message, Val *error) {
    Val out = rose_record(1);
    PTR(Record, out)->fields[0] = rose_cstring(message);
    *error = out;
    return 0;
}

static void close_connection(Handle *h) {
    if (h->descriptor >= 0) close((int)h->descriptor);
    h->descriptor = -1;
}

/* Connects without waiting longer than `timeout` milliseconds. */
static int connect_within(const struct addrinfo *a, int timeout) {
    int s = socket(a->ai_family, a->ai_socktype | SOCK_CLOEXEC, a->ai_protocol);
    if (s < 0) return -1;
    int flags = fcntl(s, F_GETFL);
    fcntl(s, F_SETFL, flags | O_NONBLOCK);
    if (connect(s, a->ai_addr, a->ai_addrlen)) {
        struct pollfd ready = { s, POLLOUT, 0 };
        int code = errno;
        socklen_t size = sizeof code;
        if (code == EINPROGRESS && poll(&ready, 1, timeout) == 1) getsockopt(s, SOL_SOCKET, SO_ERROR, &code, &size);
        else if (code == EINPROGRESS) code = ETIMEDOUT;
        if (code) {
            close(s);
            errno = code;
            return -1;
        }
    }
    fcntl(s, F_SETFL, flags);
    struct timeval limit = { timeout / 1000, (timeout % 1000) * 1000 };
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof limit);
    setsockopt(s, SOL_SOCKET, SO_SNDTIMEO, &limit, sizeof limit);
    return s;
}

Val rose_net_connect(Val host, int64_t port, int64_t timeout, Val *error) {
    const Text *name = PTR(Text, host);
    if (rose_cancelled()) return failure("cancelled: another task failed", error);
    if (strlen(name->data) != (size_t)name->len) return failure("invalid host", error);
    if (port < 1 || port > 65535) return failure("the port must be between 1 and 65535", error);
    if (timeout < 1 || timeout > 3600000) return failure("the timeout must be between 1 and 3600000", error);
    char service[16];
    snprintf(service, sizeof service, "%d", (int)port);
    struct addrinfo hints = { .ai_family = AF_UNSPEC, .ai_socktype = SOCK_STREAM }, *found;
    int code = getaddrinfo(name->data, service, &hints, &found);
    if (code) return failure(gai_strerror(code), error);
    int s = -1;
    for (struct addrinfo *a = found; a && s < 0; a = a->ai_next) s = connect_within(a, (int)timeout);
    int why = errno;
    freeaddrinfo(found);
    if (s < 0) return failure(strerror(why), error);
    Handle *h = rose_alloc(sizeof *h);
    *h = (Handle){ 1, close_connection, s };
    return VAL(h);
}

Val rose_net_send(Val connection, Val data, Val *error) {
    int s = (int)PTR(Handle, connection)->descriptor;
    if (s < 0) return failure("the connection is closed", error);
    const char *at = PTR(Text, data)->data;
    size_t left = (size_t)PTR(Text, data)->len;
    while (left) {
        ssize_t sent = send(s, at, left, MSG_NOSIGNAL);
        if (sent <= 0) return failure(strerror(errno), error);
        at += sent;
        left -= (size_t)sent;
    }
    return 0;
}

Val rose_net_receive(Val connection, int64_t limit, Val *error) {
    int s = (int)PTR(Handle, connection)->descriptor;
    if (s < 0) return failure("the connection is closed", error);
    if (limit < 1 || limit > RECEIVE_LIMIT) return failure("the limit must be between 1 and 16 MiB", error);
    char *data = rose_alloc((size_t)limit);
    ssize_t n = recv(s, data, (size_t)limit, 0);
    if (n < 0) {
        const char *why = errno == EAGAIN ? "timed out" : strerror(errno);
        rose_free(data);
        return failure(why, error);
    }
    Val out = rose_text(data, n);
    rose_free(data);
    return out;
}

Val rose_net_close(Val connection) {
    close_connection(PTR(Handle, connection));
    return 0;
}
