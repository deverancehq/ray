/* What the database libraries share: values cross between Rose and SQL as
 * cells, converted following the type descriptors. */
#ifndef ROSE_DATABASE_H
#define ROSE_DATABASE_H
#include "rose.h"

enum { CELL_NULL, CELL_INTEGER, CELL_FLOAT, CELL_TEXT, CELL_BYTES };

typedef struct {
    int kind;
    int64_t integer;
    double number;
    const char *data; /* text or bytes; not owned */
    size_t length;
    char spelled[40]; /* holds the text of a decimal */
} Cell;

/* One parameter: by name when it comes from a record or a map, else by place. */
typedef struct {
    const char *name;
    Cell cell;
} Parameter;

/* The parameters in `values`; 0 with `*why` set when they cannot be sent. */
Parameter *rose_parameters(Val values, const RoseType *type, size_t *count, const char **why);
/* A Rose value of `type` from a cell; false with `why` filled. */
bool rose_from_cell(const Cell *cell, const RoseType *type, Val *out, char *why, size_t room);
/* How many columns a row of `type` takes, and the name of each (0 when the row
 * is a single value). */
int64_t rose_row_columns(const RoseType *type);
const char *rose_row_name(const RoseType *type, int64_t column);
/* A row of `type` from its cells, in the order of `rose_row_name`. */
bool rose_row(const RoseType *type, const Cell *cells, Val *out, char *why, size_t room);
/* The `Error { message }` of a database library. */
Val rose_database_error(const char *message, Val *error);
#endif
