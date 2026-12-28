#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "database.h"

Val rose_database_error(const char *message, Val *error) {
    Val out = rose_record(1);
    PTR(Record, out)->fields[0] = rose_cstring(message);
    *error = out;
    return 0;
}

static void spell_decimal(int64_t value, char *out, size_t room) {
    int64_t whole = value / DECIMAL_SCALE, part = value % DECIMAL_SCALE;
    if (part < 0) part = -part;
    snprintf(out, room, "%s%lld.%06lld", value < 0 && !whole ? "-" : "", (long long)whole, (long long)part);
}

static bool cell_of(Val v, const RoseType *t, Cell *cell) {
    switch (t->kind) {
    case K_INTEGER: cell->kind = CELL_INTEGER; cell->integer = v; return true;
    case K_BOOLEAN: cell->kind = CELL_INTEGER; cell->integer = v != 0; return true;
    case K_FLOAT: cell->kind = CELL_FLOAT; memcpy(&cell->number, &v, 8); return true;
    case K_DECIMAL: /* as text, which keeps every digit */
        spell_decimal(v, cell->spelled, sizeof cell->spelled);
        cell->kind = CELL_TEXT;
        cell->data = cell->spelled;
        cell->length = strlen(cell->spelled);
        return true;
    case K_TEXT:
    case K_BYTES:
        cell->kind = t->kind == K_TEXT ? CELL_TEXT : CELL_BYTES;
        cell->data = PTR(Text, v)->data;
        cell->length = (size_t)PTR(Text, v)->len;
        return true;
    case K_OPTIONAL:
        if (!v) return cell->kind = CELL_NULL, true;
        return cell_of(PTR(Box, v)->value, t->a, cell);
    case K_UNION: { /* a variant without fields travels as its name */
        const RoseVariant *variant = &t->variants[PTR(Union, v)->tag];
        if (variant->count) return false;
        cell->kind = CELL_TEXT;
        cell->data = variant->name;
        cell->length = strlen(variant->name);
        return true;
    }
    default: return false;
    }
}

Parameter *rose_parameters(Val values, const RoseType *type, size_t *count, const char **why) {
    int64_t n = 0;
    if (type->kind == K_RECORD) n = type->variants[0].count;
    else if (type->kind == K_LIST) n = PTR(List, values)->len;
    else if (type->kind == K_MAP && type->a->kind == K_TEXT) n = PTR(Map, values)->len;
    else {
        *why = "parameters are a record, a list or a map with text keys";
        return 0;
    }
    Parameter *out = rose_alloc(((size_t)n + 1) * sizeof *out);
    for (int64_t i = 0, slot = 0; i < n; i++) {
        Val value;
        const RoseType *t;
        if (type->kind == K_RECORD) {
            out[i].name = type->variants[0].fields[i].name;
            value = PTR(Record, values)->fields[i];
            t = type->variants[0].fields[i].type;
        } else if (type->kind == K_LIST) {
            value = PTR(List, values)->items[i];
            t = type->a;
        } else {
            while (!rose_entry(PTR(Map, values), slot)) slot++;
            out[i].name = PTR(Text, PTR(Map, values)->keys[slot])->data;
            value = PTR(Map, values)->values[slot++];
            t = type->b;
        }
        if (!cell_of(value, t, &out[i].cell)) {
            *why = "a parameter has a type a database cannot hold";
            rose_free(out);
            return 0;
        }
    }
    *count = (size_t)n;
    return out;
}

static bool wrong(const RoseType *t, const Cell *cell, char *why, size_t room) {
    static const char *const held[] = { "NULL", "an integer", "a floating point number", "a text", "bytes" };
    snprintf(why, room, "a column holds %s, which is not a `%s`", held[cell->kind], t->name ? t->name : "value");
    return false;
}

/* `-12.5` to millionths, without going through floating point. */
static bool parse_decimal(const char *data, size_t length, int64_t *out) {
    size_t i = 0;
    bool negative = i < length && data[i] == '-';
    if (negative) i++;
    int64_t value = 0, digits = 0, after = -1;
    for (; i < length; i++) {
        if (data[i] == '.' && after < 0) {
            after = 0;
            continue;
        }
        if (data[i] < '0' || data[i] > '9') return false;
        if (after >= 6) {
            if (data[i] != '0') return false; /* finer than a Decimal keeps */
            continue;
        }
        if (__builtin_mul_overflow(value, 10, &value) || __builtin_add_overflow(value, data[i] - '0', &value)) return false;
        digits++;
        if (after >= 0) after++;
    }
    for (int64_t scale = after < 0 ? 0 : after; scale < 6; scale++)
        if (__builtin_mul_overflow(value, 10, &value)) return false;
    *out = negative ? -value : value;
    return digits > 0;
}

bool rose_from_cell(const Cell *cell, const RoseType *t, Val *out, char *why, size_t room) {
    if (t->kind == K_OPTIONAL) {
        if (cell->kind == CELL_NULL) return *out = 0, true;
        Val inner;
        if (!rose_from_cell(cell, t->a, &inner, why, room)) return false;
        return *out = rose_box(inner), true;
    }
    if (cell->kind == CELL_NULL) return wrong(t, cell, why, room);
    switch (t->kind) {
    case K_INTEGER:
        if (cell->kind != CELL_INTEGER) return wrong(t, cell, why, room);
        return *out = cell->integer, true;
    case K_BOOLEAN:
        if (cell->kind != CELL_INTEGER || (cell->integer != 0 && cell->integer != 1)) return wrong(t, cell, why, room);
        return *out = cell->integer, true;
    case K_FLOAT: {
        double x = cell->kind == CELL_FLOAT ? cell->number : (double)cell->integer;
        if (cell->kind == CELL_TEXT) { /* an exact number, such as a `sum` */
            char copy[64], *end;
            if (cell->length >= sizeof copy || !cell->length) return wrong(t, cell, why, room);
            memcpy(copy, cell->data, cell->length);
            copy[cell->length] = 0;
            x = strtod(copy, &end);
            if (*end) return wrong(t, cell, why, room);
        } else if (cell->kind != CELL_FLOAT && cell->kind != CELL_INTEGER) {
            return wrong(t, cell, why, room);
        }
        return memcpy(out, &x, 8), true;
    }
    case K_DECIMAL: {
        int64_t value;
        if (cell->kind == CELL_TEXT && parse_decimal(cell->data, cell->length, &value)) return *out = value, true;
        if (cell->kind == CELL_INTEGER && !__builtin_mul_overflow(cell->integer, DECIMAL_SCALE, &value)) return *out = value, true;
        /* SQLite keeps a `numeric` as floating point: exact to six places. */
        if (cell->kind == CELL_FLOAT && cell->number > -9e9 && cell->number < 9e9) {
            value = (int64_t)(cell->number * DECIMAL_SCALE + (cell->number < 0 ? -0.5 : 0.5));
            if ((double)value / DECIMAL_SCALE == cell->number) return *out = value, true;
        }
        return wrong(t, cell, why, room);
    }
    case K_TEXT:
    case K_BYTES:
        if (cell->kind != CELL_TEXT && cell->kind != CELL_BYTES) return wrong(t, cell, why, room);
        return *out = rose_text(cell->data, (int64_t)cell->length), true;
    case K_UNION:
        for (int64_t i = 0; cell->kind == CELL_TEXT && i < t->count; i++) {
            const RoseVariant *variant = &t->variants[i];
            if (!variant->count && strlen(variant->name) == cell->length && !memcmp(variant->name, cell->data, cell->length)) {
                Val made = rose_record(1);
                PTR(Union, made)->tag = i;
                return *out = made, true;
            }
        }
        return wrong(t, cell, why, room);
    default: return wrong(t, cell, why, room);
    }
}

int64_t rose_row_columns(const RoseType *type) {
    return type->kind == K_RECORD ? type->variants[0].count : 1;
}

const char *rose_row_name(const RoseType *type, int64_t column) {
    return type->kind == K_RECORD ? type->variants[0].fields[column].name : 0;
}

bool rose_row(const RoseType *type, const Cell *cells, Val *out, char *why, size_t room) {
    if (type->kind != K_RECORD) return rose_from_cell(&cells[0], type, out, why, room);
    const RoseVariant *record = &type->variants[0];
    Val row = rose_record(record->count);
    for (int64_t i = 0; i < record->count; i++) {
        if (!rose_from_cell(&cells[i], record->fields[i].type, &PTR(Record, row)->fields[i], why, room)) {
            size_t used = strlen(why);
            snprintf(why + used, room - used, " (field `%s`)", record->fields[i].name);
            for (int64_t j = 0; j < i; j++) rose_release(PTR(Record, row)->fields[j], record->fields[j].type);
            rose_free(PTR(void, row));
            return false;
        }
    }
    *out = row;
    return true;
}
