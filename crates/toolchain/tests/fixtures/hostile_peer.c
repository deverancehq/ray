/* A peer that `shared_memory.rs` runs against a Ray program: it sends what must
 * be refused, and tries to shrink what was accepted. */
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#define COUNT 6

static int memory(unsigned flags, int seals) {
    int fd = memfd_create("peer", flags);
    if (ftruncate(fd, 8192) || (seals && fcntl(fd, F_ADD_SEALS, seals))) return -1;
    return fd;
}

int main(void) {
    struct sockaddr_un to = { .sun_family = AF_UNIX, .sun_path = "peer.sock" };
    int s = socket(AF_UNIX, SOCK_STREAM, 0);
    if (connect(s, (struct sockaddr *)&to, sizeof to)) return 1;

    int sealed = memory(MFD_ALLOW_SEALING, F_SEAL_SHRINK);
    char link[64];
    snprintf(link, sizeof link, "/proc/self/fd/%d", sealed);
    int pipes[2];
    if (pipe(pipes)) return 1;
    int fds[COUNT] = {
        memory(0, 0),                              /* cannot be sealed */
        open("peer.sock.file", O_RDWR | O_CREAT, 0600), /* a file */
        pipes[0],
        memory(MFD_ALLOW_SEALING, F_SEAL_SHRINK | F_SEAL_WRITE),
        open(link, O_RDONLY),
        memory(MFD_ALLOW_SEALING, 0),              /* sealed by the receiver */
    };
    if (write(fds[1], "secret", 6) != 6) return 1;

    union {
        struct cmsghdr align;
        char space[CMSG_SPACE(sizeof fds)];
    } control = {0};
    struct iovec part = { "x", 1 };
    struct msghdr message = { .msg_iov = &part, .msg_iovlen = 1, .msg_control = control.space,
                              .msg_controllen = sizeof control.space };
    struct cmsghdr *header = CMSG_FIRSTHDR(&message);
    header->cmsg_level = SOL_SOCKET;
    header->cmsg_type = SCM_RIGHTS;
    header->cmsg_len = CMSG_LEN(sizeof fds);
    memcpy(CMSG_DATA(header), fds, sizeof fds);
    if (sendmsg(s, &message, 0) != 1) return 1;

    char reply[16];
    if (read(s, reply, sizeof reply) <= 0) return 1;
    const char *result = ftruncate(fds[5], 0) ? "kept" : "shrunk";
    return write(s, result, strlen(result)) < 0;
}
