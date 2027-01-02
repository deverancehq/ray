/* Shared by the client and the server. */
#ifndef RAY_HTTP_H
#define RAY_HTTP_H
#include "ray.h"

#define RAY_BODY_LIMIT (32u << 20)

extern const RayType ray_type_headers; /* Map<Text, Text> */
/* Adds one `Name: value` line; names are stored in lower case. */
bool ray_header_add(Val headers, const char *line, size_t n);
bool ray_header_valid(const Text *name, const Text *value);

/* network.c: TLS for the server. */
void *ray_tls_server(const char *certificate, const char *key, const char **why);
void *ray_tls_accept(void *server, int socket);
int ray_tls_read(void *session, void *to, int n);
int ray_tls_write(void *session, const void *from, int n);
void ray_tls_close(void *session);
/* network.c: what the database client dials with. */
void *ray_tls_client(int socket, const char *name);
/* A context with certificates of one's own, and a session over it. */
void *ray_tls_context(const Text *authority, const Text *certificate, const Text *key, const char **why);
void ray_tls_context_free(void *context);
void *ray_tls_client_in(void *context, int socket, const char *name);
int ray_dial(Val host, int64_t port, int64_t timeout, const char *const *hosts, int64_t count, Val *error);
#endif
