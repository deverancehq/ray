/* Shared by the client and the server. */
#ifndef ROSE_HTTP_H
#define ROSE_HTTP_H
#include "rose.h"

#define ROSE_BODY_LIMIT (32u << 20)

extern const RoseType rose_type_headers; /* Map<Text, Text> */
/* Adds one `Name: value` line; names are stored in lower case. */
bool rose_header_add(Val headers, const char *line, size_t n);
bool rose_header_valid(const Text *name, const Text *value);

/* net.c: TLS for the server. */
void *rose_tls_server(const char *certificate, const char *key, const char **why);
void *rose_tls_accept(void *server, int socket);
int rose_tls_read(void *session, void *to, int n);
int rose_tls_write(void *session, const void *from, int n);
void rose_tls_close(void *session);
/* net.c: what the database client dials with. */
void *rose_tls_client(int socket, const char *name);
int rose_dial(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error);
#endif
