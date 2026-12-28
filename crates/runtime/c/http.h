/* Shared by the client and the server. */
#ifndef ROSE_HTTP_H
#define ROSE_HTTP_H
#include "rose.h"

#define ROSE_BODY_LIMIT (32u << 20)

extern const RoseType rose_type_headers; /* Map<Text, Text> */
/* Adds one `Name: value` line; names are stored in lower case. */
bool rose_header_add(Val headers, const char *line, size_t n);
bool rose_header_valid(const Text *name, const Text *value);
#endif
