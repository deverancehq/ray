/* The `sqlite` library, over the system's libsqlite3, loaded when first used. */
#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <strings.h>
#include "database.h"

enum { OK = 0, ROW = 100, DONE = 101, INTEGER = 1, FLOAT = 2, TEXT = 3, BLOB = 4, NOTHING = 5 };

static struct {
    int (*open)(const char *, void **);
    int (*close)(void *);
    int (*prepare)(void *, const char *, int, void **, const char **);
    int (*step)(void *);
    int (*finalize)(void *);
    const char *(*message)(void *);
    int (*changes)(void *);
    int (*busy)(void *, int);
    int (*parameters)(void *);
    int (*parameter)(void *, const char *);
    int (*bind_int)(void *, int, long long);
    int (*bind_double)(void *, int, double);
    int (*bind_text)(void *, int, const char *, int, void (*)(void *));
    int (*bind_blob)(void *, int, const void *, int, void (*)(void *));
    int (*bind_null)(void *, int);
    int (*columns)(void *);
    const char *(*column_name)(void *, int);
    int (*column_type)(void *, int);
    long long (*column_int)(void *, int);
    double (*column_double)(void *, int);
    const unsigned char *(*column_text)(void *, int);
    const void *(*column_blob)(void *, int);
    int (*column_bytes)(void *, int);
} sql;

static bool loaded;
static pthread_once_t once = PTHREAD_ONCE_INIT;

static void load(void) {
    void *lib = dlopen("libsqlite3.so.0", RTLD_NOW);
    if (!lib) return;
#define SYMBOL(field, name) if (!(*(void **)&sql.field = dlsym(lib, "sqlite3_" name))) return
    SYMBOL(open, "open"); SYMBOL(close, "close_v2"); SYMBOL(prepare, "prepare_v2"); SYMBOL(step, "step");
    SYMBOL(finalize, "finalize"); SYMBOL(message, "errmsg"); SYMBOL(changes, "changes"); SYMBOL(busy, "busy_timeout");
    SYMBOL(parameters, "bind_parameter_count"); SYMBOL(parameter, "bind_parameter_index");
    SYMBOL(bind_int, "bind_int64"); SYMBOL(bind_double, "bind_double"); SYMBOL(bind_text, "bind_text");
    SYMBOL(bind_blob, "bind_blob"); SYMBOL(bind_null, "bind_null");
    SYMBOL(columns, "column_count"); SYMBOL(column_name, "column_name"); SYMBOL(column_type, "column_type");
    SYMBOL(column_int, "column_int64"); SYMBOL(column_double, "column_double"); SYMBOL(column_text, "column_text");
    SYMBOL(column_blob, "column_blob"); SYMBOL(column_bytes, "column_bytes");
    loaded = true;
}

typedef struct {
    Handle handle;
    void *database;
} Database;

static void destroy(Handle *h) {
    sql.close(((Database *)h)->database);
}

Val rose_sqlite_open(Val path, Val *error) {
    pthread_once(&once, load);
    if (!loaded) return rose_database_error("could not load libsqlite3.so.0", error);
    void *opened = 0;
    if (sql.open(PTR(Text, path)->data, &opened) != OK) {
        char why[256];
        snprintf(why, sizeof why, "%s", opened ? sql.message(opened) : "out of memory");
        if (opened) sql.close(opened);
        return rose_database_error(why, error);
    }
    sql.busy(opened, 5000);
    Database *d = rose_alloc(sizeof *d);
    *d = (Database){ { 1, destroy, -1 }, opened };
    return VAL(d);
}

/* The statement with its parameters bound, or 0 with `*error` set. */
static void *ready(void *database, Val query, Val values, const RoseType *type, Val *error) {
    const char *source = PTR(Text, query)->data, *rest = 0;
    void *statement = 0;
    if (sql.prepare(database, source, -1, &statement, &rest) != OK)
        return rose_database_error(sql.message(database), error), (void *)0;
    while (rest && (*rest == ' ' || *rest == '\n' || *rest == ';')) rest++;
    const char *why = 0;
    size_t count = 0;
    Parameter *parameters = 0;
    if (!statement || (rest && *rest)) why = "give one statement at a time";
    else parameters = rose_parameters(values, type, &count, &why);
    if (parameters && (int)count != sql.parameters(statement)) why = "the statement takes another number of parameters";
    for (size_t i = 0; !why && i < count; i++) {
        int at = (int)i + 1;
        if (parameters[i].name) {
            char marked[256];
            at = 0;
            for (const char *mark = ":@$"; *mark && !at; mark++) {
                snprintf(marked, sizeof marked, "%c%s", *mark, parameters[i].name);
                at = sql.parameter(statement, marked);
            }
            if (!at) {
                why = "a parameter has no `:name` in the statement";
                break;
            }
        }
        const Cell *c = &parameters[i].cell;
        void (*copy)(void *) = (void (*)(void *))(intptr_t)-1; /* SQLITE_TRANSIENT */
        int bound = c->kind == CELL_NULL      ? sql.bind_null(statement, at)
                    : c->kind == CELL_INTEGER ? sql.bind_int(statement, at, c->integer)
                    : c->kind == CELL_FLOAT   ? sql.bind_double(statement, at, c->number)
                    : c->kind == CELL_TEXT    ? sql.bind_text(statement, at, c->data, (int)c->length, copy)
                                              : sql.bind_blob(statement, at, c->data, (int)c->length, copy);
        if (bound != OK) why = sql.message(database);
    }
    rose_free(parameters);
    if (why) {
        rose_database_error(why, error);
        sql.finalize(statement);
        return 0;
    }
    return statement;
}

int64_t rose_sqlite_executeWith(Val database, Val query, Val values, const RoseType *database_type,
                                const RoseType *query_type, const RoseType *type, Val *error) {
    (void)database_type;
    (void)query_type;
    void *d = PTR(Database, database)->database;
    void *statement = ready(d, query, values, type, error);
    if (!statement) return 0;
    int step;
    while ((step = sql.step(statement)) == ROW) {}
    int64_t changed = sql.changes(d);
    if (step != DONE) rose_database_error(sql.message(d), error);
    sql.finalize(statement);
    return changed;
}

static Cell column(void *statement, int i) {
    Cell c = { 0 };
    switch (sql.column_type(statement, i)) {
    case INTEGER: c.kind = CELL_INTEGER; c.integer = sql.column_int(statement, i); break;
    case FLOAT: c.kind = CELL_FLOAT; c.number = sql.column_double(statement, i); break;
    case TEXT:
        c.kind = CELL_TEXT;
        c.data = (const char *)sql.column_text(statement, i);
        c.length = (size_t)sql.column_bytes(statement, i);
        break;
    case BLOB:
        c.kind = CELL_BYTES;
        c.data = sql.column_blob(statement, i);
        c.length = (size_t)sql.column_bytes(statement, i);
        if (!c.data) c.data = "";
        break;
    default: c.kind = CELL_NULL;
    }
    return c;
}

/* The rows as a list of `into`'s item type. */
Val rose_sqlite_fill(Val database, Val query, Val values, Val into, const RoseType *database_type,
                     const RoseType *query_type, const RoseType *type, const RoseType *list, Val *error) {
    (void)into;
    (void)database_type;
    (void)query_type;
    void *d = PTR(Database, database)->database;
    void *statement = ready(d, query, values, type, error);
    if (!statement) return 0;
    const RoseType *row = list->a;
    int64_t wanted = rose_row_columns(row);
    int *places = rose_alloc((size_t)wanted * sizeof *places + 1);
    Cell *cells = rose_alloc((size_t)wanted * sizeof *cells + 1);
    char why[256] = "";
    int have = sql.columns(statement);
    for (int64_t i = 0; i < wanted && !why[0]; i++) {
        const char *name = rose_row_name(row, i);
        places[i] = name ? -1 : 0;
        for (int c = 0; name && c < have; c++)
            if (!strcasecmp(sql.column_name(statement, c), name)) places[i] = c;
        if (places[i] < 0) snprintf(why, sizeof why, "the result has no column `%s`", name);
    }
    if (!why[0] && !rose_row_name(row, 0) && have != 1) snprintf(why, sizeof why, "one column was expected, not %d", have);
    Val out = rose_list_new(0);
    int step = DONE;
    while (!why[0] && (step = sql.step(statement)) == ROW) {
        for (int64_t i = 0; i < wanted; i++) cells[i] = column(statement, places[i]);
        Val made;
        if (rose_row(row, cells, &made, why, sizeof why)) rose_list_push(out, made);
    }
    if (!why[0] && step != DONE) snprintf(why, sizeof why, "%s", sql.message(d));
    rose_free(cells);
    rose_free(places);
    sql.finalize(statement);
    if (!why[0]) return out;
    rose_release(out, list);
    return rose_database_error(why, error);
}
