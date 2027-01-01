/* What the database libraries share: values cross between Ray and SQL as
 * cells, converted following the type descriptors. */
#ifndef RAY_DATABASE_H
#define RAY_DATABASE_H
#include "ray.h"

enum { CELL_NULL, CELL_INTEGER, CELL_FLOAT, CELL_TEXT, CELL_BYTES };

typedef struct {
    int kind;
    int64_t integer;
    double number;
    const char *data; /* text or bytes; not owned */
    size_t length;
    char spelled[RAY_SCALAR]; /* holds the text of a decimal */
} Cell;

/* One parameter: by name when it comes from a record or a map, else by place. */
typedef struct {
    const char *name;
    Cell cell;
} Parameter;

/* The parameters in `values`; 0 with `*why` set when they cannot be sent. */
Parameter *ray_parameters(Val values, const RayType *type, size_t *count, const char **why);
/* A Ray value of `type` from a cell; false with `why` filled. */
bool ray_from_cell(const Cell *cell, const RayType *type, Val *out, char *why, size_t room);
/* How many columns a row of `type` takes, and the name of each (0 when the row
 * is a single value). */
int64_t ray_row_columns(const RayType *type);
const char *ray_row_name(const RayType *type, int64_t column);
/* A row of `type` from its cells, in the order of `ray_row_name`. */
bool ray_row(const RayType *type, const Cell *cells, Val *out, char *why, size_t room);
#endif
