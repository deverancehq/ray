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
    int (*authorizer)(void *, int (*)(void *, int, const char *, const char *, const char *, const char *), void *);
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
    SYMBOL(finalize, "finalize"); SYMBOL(message, "errmsg"); SYMBOL(changes, "changes"); SYMBOL(busy, "busy_timeout"); SYMBOL(authorizer, "set_authorizer");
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
    /* The count of changes and the last message belong to the connection. */
    pthread_mutex_t lock;
} Database;

static void destroy(Handle *h) {
    sql.close(((Database *)h)->database);
    pthread_mutex_destroy(&((Database *)h)->lock);
}

/* Another file is only reached by opening it, which needs `uses files`: not by
 * `attach` or `vacuum into`. */
static int authorize(void *unused, int action, const char *file, const char *b, const char *c, const char *d) {
    (void)unused; (void)b; (void)c; (void)d;
    return action == 24 /* attach */ && file && *file && strcmp(file, ":memory:") ? 1 /* deny */ : OK;
}

/* Opens what is already known to be allowed. */
static Val connect(const char *path, Val *error) {
    void *opened = 0;
    if (sql.open(path, &opened) != OK) {
        char why[256];
        snprintf(why, sizeof why, "%s", opened ? sql.message(opened) : "out of memory");
        if (opened) sql.close(opened);
        return ray_error(why, error);
    }
    sql.busy(opened, 5000);
    sql.authorizer(opened, authorize, 0);
    Database *d = ray_alloc(sizeof *d);
    *d = (Database){ .handle = { 1, destroy, -1 }, .database = opened };
    pthread_mutex_init(&d->lock, 0);
    return VAL(d);
}

Val ray_sqlite_open(Val path, Val *error) {
    pthread_once(&once, load);
    if (!loaded) return ray_error("could not load libsqlite3.so.0", error);
    ray_confine_path(PTR(Text, path)->data);
    if (strlen(PTR(Text, path)->data) != (size_t)PTR(Text, path)->len)
        return ray_error("the path holds a NUL character", error);
    return connect(PTR(Text, path)->data, error);
}

Val ray_sqlite_memory(Val *error) {
    pthread_once(&once, load);
    if (!loaded) return ray_error("could not load libsqlite3.so.0", error);
    return connect(":memory:", error);
}

/* The statement with its parameters bound, or 0 with `*error` set. */
static void *ready(void *database, Val query, Val values, const RayType *type, Val *error) {
    const char *source = PTR(Text, query)->data, *rest = 0;
    void *statement = 0;
    if (sql.prepare(database, source, -1, &statement, &rest) != OK)
        return ray_error(sql.message(database), error), (void *)0;
    const char *why = 0;
    /* Comments and semicolons after it are fine; a second statement is not. */
    while (statement && rest && *rest) {
        void *more = 0;
        const char *after = 0;
        int code = sql.prepare(database, rest, -1, &more, &after);
        if (more) sql.finalize(more);
        if (code != OK || more) why = "give one statement at a time";
        if (code != OK || more || after == rest) break;
        rest = after;
    }
    size_t count = 0;
    Parameter *parameters = 0;
    if (!statement && !why) why = "give one statement at a time";
    else if (!why) parameters = ray_parameters(values, type, &count, &why);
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
    ray_free(parameters);
    if (why) {
        ray_error(why, error);
        sql.finalize(statement);
        return 0;
    }
    return statement;
}

int64_t ray_sqlite_executeWith(Val database, Val query, Val values, const RayType *database_type,
                                const RayType *query_type, const RayType *type, Val *error) {
    (void)database_type;
    (void)query_type;
    Database *held = PTR(Database, database);
    void *d = held->database;
    pthread_mutex_lock(&held->lock);
    void *statement = ready(d, query, values, type, error);
    if (!statement) return pthread_mutex_unlock(&held->lock), 0;
    int step;
    while ((step = sql.step(statement)) == ROW) {}
    int64_t changed = sql.changes(d);
    if (step != DONE) ray_error(sql.message(d), error);
    sql.finalize(statement);
    pthread_mutex_unlock(&held->lock);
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
Val ray_sqlite_fill(Val database, Val query, Val values, Val into, const RayType *database_type,
                     const RayType *query_type, const RayType *type, const RayType *list, Val *error) {
    (void)into;
    (void)database_type;
    (void)query_type;
    Database *held = PTR(Database, database);
    void *d = held->database;
    pthread_mutex_lock(&held->lock);
    void *statement = ready(d, query, values, type, error);
    if (!statement) return pthread_mutex_unlock(&held->lock), (Val)0;
    const RayType *row = list->a;
    int64_t wanted = ray_row_columns(row);
    int *places = ray_alloc((size_t)wanted * sizeof *places + 1);
    Cell *cells = ray_alloc((size_t)wanted * sizeof *cells + 1);
    char why[256] = "";
    int have = sql.columns(statement);
    for (int64_t i = 0; i < wanted && !why[0]; i++) {
        const char *name = ray_row_name(row, i);
        places[i] = name ? -1 : 0;
        for (int c = 0; name && c < have; c++)
            if (!strcasecmp(sql.column_name(statement, c), name)) places[i] = c;
        if (places[i] < 0) snprintf(why, sizeof why, "the result has no column `%s`", name);
    }
    if (!why[0] && !ray_row_name(row, 0) && have != 1) snprintf(why, sizeof why, "one column was expected, not %d", have);
    Val out = ray_list_new(0);
    int step = DONE;
    while (!why[0] && (step = sql.step(statement)) == ROW) {
        for (int64_t i = 0; i < wanted; i++) cells[i] = column(statement, places[i]);
        Val made;
        if (ray_row(row, cells, &made, why, sizeof why)) ray_list_push(out, made);
    }
    if (!why[0] && step != DONE) snprintf(why, sizeof why, "%s", sql.message(d));
    ray_free(cells);
    ray_free(places);
    sql.finalize(statement);
    pthread_mutex_unlock(&held->lock);
    if (!why[0]) return out;
    ray_release(out, list);
    return ray_error(why, error);
}

void ray_sqlite_hold(void) { ray_shielded++; }

void ray_sqlite_resume(void) { ray_shielded--; }
