#ifndef RAY_RUNTIME_H
#define RAY_RUNTIME_H

#include <stdint.h>

typedef enum RayTag {
  RAY_TAG_NULL = 0,
  RAY_TAG_BOOLEAN = 1,
  RAY_TAG_NUMBER = 2,
  RAY_TAG_STRING = 3,
  RAY_TAG_TABLE = 4,
  RAY_TAG_ARRAY = 5,
  RAY_TAG_FUNCTION = 6
} RayTag;

typedef struct RayValue {
  int64_t tag;
  int64_t payload;
} RayValue;

void ray_runtime_initialize(void);
void ray_runtime_shutdown(void);

RayValue ray_null(void);
RayValue ray_boolean(int64_t value);
RayValue ray_number(double value);
RayValue ray_string(const char *bytes, int64_t length);

double ray_number_value(RayValue value);
int64_t ray_boolean_value(RayValue value);
int64_t ray_is_truthy(RayValue value);

RayValue ray_concatenate(RayValue left, RayValue right);
RayValue ray_to_string(RayValue value);
int64_t ray_values_equal(RayValue left, RayValue right);
void ray_print(RayValue value);

RayValue ray_table_new(void);
RayValue ray_table_get(RayValue table, RayValue key);
void ray_table_set(RayValue table, RayValue key, RayValue value);

RayValue ray_array_new(void);
int64_t ray_array_length(RayValue array);
RayValue ray_array_get(RayValue array, int64_t index);
void ray_array_set(RayValue array, int64_t index, RayValue value);
void ray_array_push(RayValue array, RayValue value);

RayValue ray_closure_new(void *function, int64_t capture_count);
void *ray_closure_function(RayValue closure);
void ray_closure_set_capture(RayValue closure, int64_t index, RayValue value);
RayValue ray_closure_get_capture(RayValue closure, int64_t index);
void ray_closure_set_capture_pointer(RayValue closure, int64_t index, RayValue *cell);
RayValue *ray_closure_get_capture_pointer(RayValue closure, int64_t index);

RayValue *ray_cell_new(void);
int64_t ray_value_length(RayValue value);

void ray_root_register(RayValue *slot);
void ray_root_unregister(RayValue *slot);

void ray_gc_collect(void);
int64_t ray_gc_live_bytes(void);
void ray_runtime_error(const char *message);

#endif
