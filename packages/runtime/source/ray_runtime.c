#include "ray_runtime.h"

#include <setjmp.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define RAY_RUNTIME_THRESHOLD_INITIAL ((int64_t)(8 * 1024 * 1024))
#define RAY_RUNTIME_THRESHOLD_MAXIMUM ((int64_t)(32 * 1024 * 1024))
#define RAY_RUNTIME_TABLE_CAPACITY_INITIAL ((int64_t)8)
#define RAY_RUNTIME_ARRAY_CAPACITY_INITIAL ((int64_t)4)
#define RAY_RUNTIME_MARK_STACK_CAPACITY_INITIAL ((int64_t)64)
#define RAY_RUNTIME_TEXT_BUFFER_CAPACITY_INITIAL ((int64_t)32)
#define RAY_RUNTIME_EMPTY_KEY_TAG ((int64_t)(-1))
#define RAY_RUNTIME_NUMBER_TEXT_CAPACITY ((int64_t)64)

_Static_assert(sizeof(double) == sizeof(int64_t), "number payload must match the double size");

typedef enum RayObjectKind {
  RAY_OBJECT_KIND_STRING = 0,
  RAY_OBJECT_KIND_TABLE = 1,
  RAY_OBJECT_KIND_ARRAY = 2,
  RAY_OBJECT_KIND_CLOSURE = 3,
  RAY_OBJECT_KIND_CELL = 4
} RayObjectKind;

typedef struct RayObjectHeader {
  struct RayObjectHeader *next_object;
  int64_t size;
  int mark;
  RayObjectKind kind;
} RayObjectHeader;

typedef struct RayString {
  RayObjectHeader header;
  int64_t length;
  uint64_t hash;
  char bytes[];
} RayString;

typedef struct RayTableEntry {
  RayValue key;
  RayValue value;
} RayTableEntry;

typedef struct RayTable {
  RayObjectHeader header;
  RayTableEntry *entries;
  int64_t capacity;
  int64_t count;
} RayTable;

typedef struct RayArray {
  RayObjectHeader header;
  RayValue *elements;
  int64_t length;
  int64_t capacity;
} RayArray;

typedef struct RayClosure {
  RayObjectHeader header;
  void *function;
  int64_t capture_count;
  RayValue captures[];
} RayClosure;

typedef struct RayCell {
  RayObjectHeader header;
  RayValue slot;
} RayCell;

typedef struct RayTextBuffer {
  char *bytes;
  int64_t length;
  int64_t capacity;
} RayTextBuffer;

static RayObjectHeader *ray_runtime_objects = NULL;
static uintptr_t ray_runtime_stack_base = 0;
static int ray_runtime_collecting = 0;
static int64_t ray_runtime_allocated_since_collection = 0;
static int64_t ray_runtime_threshold = RAY_RUNTIME_THRESHOLD_INITIAL;
static RayValue **ray_runtime_roots = NULL;
static int64_t ray_runtime_root_count = 0;
static int64_t ray_runtime_root_capacity = 0;
static RayObjectHeader **ray_runtime_mark_stack = NULL;
static int64_t ray_runtime_mark_stack_count = 0;
static int64_t ray_runtime_mark_stack_capacity = 0;

static RayValue ray_runtime_make_value(RayTag tag, int64_t payload)
{
  RayValue value;
  value.tag = (int64_t)tag;
  value.payload = payload;
  return value;
}

static int64_t ray_runtime_payload_of(const void *object)
{
  return (int64_t)(uintptr_t)object;
}

static int ray_runtime_tag_is_traced(int64_t tag)
{
  return tag == RAY_TAG_STRING || tag == RAY_TAG_TABLE || tag == RAY_TAG_ARRAY || tag == RAY_TAG_FUNCTION;
}

static int ray_runtime_range_contains(uintptr_t start, int64_t size, uintptr_t address)
{
  if (size <= 0) {
    return 0;
  }
  return address >= start && address < start + (uintptr_t)size;
}

static int ray_runtime_object_contains(const RayObjectHeader *object, uintptr_t address)
{
  switch (object->kind) {
    case RAY_OBJECT_KIND_STRING: {
      const RayString *string = (const RayString *)object;
      return ray_runtime_range_contains((uintptr_t)object, (int64_t)sizeof(RayString) + string->length + 1, address);
    }
    case RAY_OBJECT_KIND_TABLE: {
      const RayTable *table = (const RayTable *)object;
      if (ray_runtime_range_contains((uintptr_t)object, (int64_t)sizeof(RayTable), address)) {
        return 1;
      }
      return ray_runtime_range_contains((uintptr_t)table->entries, table->capacity * (int64_t)sizeof(RayTableEntry), address);
    }
    case RAY_OBJECT_KIND_ARRAY: {
      const RayArray *array = (const RayArray *)object;
      if (ray_runtime_range_contains((uintptr_t)object, (int64_t)sizeof(RayArray), address)) {
        return 1;
      }
      return ray_runtime_range_contains((uintptr_t)array->elements, array->capacity * (int64_t)sizeof(RayValue), address);
    }
    case RAY_OBJECT_KIND_CLOSURE: {
      const RayClosure *closure = (const RayClosure *)object;
      return ray_runtime_range_contains((uintptr_t)object, (int64_t)sizeof(RayClosure) + closure->capture_count * (int64_t)sizeof(RayValue), address);
    }
    case RAY_OBJECT_KIND_CELL:
      return ray_runtime_range_contains((uintptr_t)object, (int64_t)sizeof(RayCell), address);
  }
  return 0;
}

static void ray_runtime_mark_push(RayObjectHeader *object)
{
  if (ray_runtime_mark_stack_count == ray_runtime_mark_stack_capacity) {
    int64_t capacity = ray_runtime_mark_stack_capacity == 0 ? RAY_RUNTIME_MARK_STACK_CAPACITY_INITIAL : ray_runtime_mark_stack_capacity * 2;
    RayObjectHeader **mark_stack = (RayObjectHeader **)realloc(ray_runtime_mark_stack, (size_t)capacity * sizeof(RayObjectHeader *));
    if (mark_stack == NULL) {
      ray_runtime_error("out of memory");
      return;
    }
    ray_runtime_mark_stack = mark_stack;
    ray_runtime_mark_stack_capacity = capacity;
  }
  ray_runtime_mark_stack[ray_runtime_mark_stack_count] = object;
  ray_runtime_mark_stack_count += 1;
}

static void ray_runtime_mark_address(uintptr_t address)
{
  if (address == 0) {
    return;
  }
  RayObjectHeader *object = ray_runtime_objects;
  while (object != NULL) {
    if (ray_runtime_object_contains(object, address)) {
      if (object->mark == 0) {
        object->mark = 1;
        ray_runtime_mark_push(object);
      }
      return;
    }
    object = object->next_object;
  }
}

static void ray_runtime_mark_value(RayValue value)
{
  if (ray_runtime_tag_is_traced(value.tag)) {
    ray_runtime_mark_address((uintptr_t)value.payload);
  }
}

static void ray_runtime_drain_marks(void)
{
  while (ray_runtime_mark_stack_count > 0) {
    ray_runtime_mark_stack_count -= 1;
    RayObjectHeader *object = ray_runtime_mark_stack[ray_runtime_mark_stack_count];
    switch (object->kind) {
      case RAY_OBJECT_KIND_STRING:
        break;
      case RAY_OBJECT_KIND_TABLE: {
        RayTable *table = (RayTable *)object;
        for (int64_t index = 0; index < table->capacity; index++) {
          RayTableEntry *entry = &table->entries[index];
          if (entry->key.tag == RAY_RUNTIME_EMPTY_KEY_TAG) {
            continue;
          }
          ray_runtime_mark_value(entry->key);
          ray_runtime_mark_value(entry->value);
        }
        break;
      }
      case RAY_OBJECT_KIND_ARRAY: {
        RayArray *array = (RayArray *)object;
        for (int64_t index = 0; index < array->length; index++) {
          ray_runtime_mark_value(array->elements[index]);
        }
        break;
      }
      case RAY_OBJECT_KIND_CLOSURE: {
        RayClosure *closure = (RayClosure *)object;
        for (int64_t index = 0; index < closure->capture_count; index++) {
          ray_runtime_mark_address((uintptr_t)closure->captures[index].tag);
          ray_runtime_mark_address((uintptr_t)closure->captures[index].payload);
        }
        break;
      }
      case RAY_OBJECT_KIND_CELL: {
        RayCell *cell = (RayCell *)object;
        ray_runtime_mark_address((uintptr_t)cell->slot.tag);
        ray_runtime_mark_address((uintptr_t)cell->slot.payload);
        break;
      }
    }
  }
}

static void ray_runtime_scan_words(const void *start, int64_t word_count)
{
  const unsigned char *bytes = (const unsigned char *)start;
  for (int64_t index = 0; index < word_count; index++) {
    uintptr_t word = 0;
    memcpy(&word, bytes + (size_t)index * sizeof(uintptr_t), sizeof(uintptr_t));
    ray_runtime_mark_address(word);
  }
}

static void ray_runtime_scan_stack(void)
{
  volatile char marker = 0;
  uintptr_t base = ray_runtime_stack_base;
  if (base == 0) {
    return;
  }
  uintptr_t current = (uintptr_t)&marker;
  uintptr_t lowest = current < base ? current : base;
  uintptr_t highest = current < base ? base : current;
  lowest -= lowest % sizeof(uintptr_t);
  highest -= highest % sizeof(uintptr_t);
  int64_t word_count = (int64_t)((highest - lowest) / sizeof(uintptr_t));
  ray_runtime_scan_words((const void *)lowest, word_count);
}

static void ray_runtime_release_object(RayObjectHeader *object)
{
  if (object->kind == RAY_OBJECT_KIND_TABLE) {
    free(((RayTable *)object)->entries);
  } else if (object->kind == RAY_OBJECT_KIND_ARRAY) {
    free(((RayArray *)object)->elements);
  }
  free(object);
}

static void ray_runtime_sweep(void)
{
  RayObjectHeader **link = &ray_runtime_objects;
  while (*link != NULL) {
    RayObjectHeader *object = *link;
    if (object->mark != 0) {
      object->mark = 0;
      link = &object->next_object;
    } else {
      *link = object->next_object;
      ray_runtime_release_object(object);
    }
  }
}

static void ray_runtime_collect(void)
{
  if (ray_runtime_collecting) {
    return;
  }
  ray_runtime_collecting = 1;
  jmp_buf register_spill;
  (void)setjmp(register_spill);
  for (RayObjectHeader *object = ray_runtime_objects; object != NULL; object = object->next_object) {
    object->mark = 0;
  }
  for (int64_t index = 0; index < ray_runtime_root_count; index++) {
    ray_runtime_mark_value(*ray_runtime_roots[index]);
  }
  ray_runtime_scan_stack();
  ray_runtime_scan_words(&register_spill, (int64_t)(sizeof(jmp_buf) / sizeof(uintptr_t)));
  ray_runtime_drain_marks();
  ray_runtime_sweep();
  ray_runtime_allocated_since_collection = 0;
  if (ray_runtime_threshold < RAY_RUNTIME_THRESHOLD_MAXIMUM) {
    ray_runtime_threshold *= 2;
    if (ray_runtime_threshold > RAY_RUNTIME_THRESHOLD_MAXIMUM) {
      ray_runtime_threshold = RAY_RUNTIME_THRESHOLD_MAXIMUM;
    }
  }
  ray_runtime_collecting = 0;
}

static RayObjectHeader *ray_runtime_allocate_object(RayObjectKind kind, int64_t size)
{
  if (ray_runtime_allocated_since_collection > ray_runtime_threshold) {
    ray_runtime_collect();
  }
  RayObjectHeader *object = (RayObjectHeader *)calloc(1, (size_t)size);
  if (object == NULL) {
    ray_runtime_error("out of memory");
    return NULL;
  }
  object->next_object = ray_runtime_objects;
  object->size = size;
  object->mark = 0;
  object->kind = kind;
  ray_runtime_objects = object;
  ray_runtime_allocated_since_collection += size;
  return object;
}

static uint64_t ray_runtime_hash_bytes(const char *bytes, int64_t length)
{
  uint64_t hash = UINT64_C(14695981039346656037);
  for (int64_t index = 0; index < length; index++) {
    hash ^= (uint64_t)(unsigned char)bytes[index];
    hash *= UINT64_C(1099511628211);
  }
  return hash;
}

static uint64_t ray_runtime_hash_number(double number)
{
  uint64_t bits = 0;
  if (number == 0.0) {
    bits = 0;
  } else if (number != number) {
    bits = UINT64_C(0x7ff8000000000000);
  } else {
    memcpy(&bits, &number, sizeof(bits));
  }
  return bits;
}

static uint64_t ray_runtime_hash_value(RayValue value)
{
  switch (value.tag) {
    case RAY_TAG_NULL:
      return 0;
    case RAY_TAG_BOOLEAN:
      return value.payload != 0 ? UINT64_C(0x9e3779b97f4a7c15) : UINT64_C(0x517cc1b727220a95);
    case RAY_TAG_NUMBER:
      return ray_runtime_hash_number(ray_number_value(value));
    case RAY_TAG_STRING:
      if (value.payload == 0) {
        return 0;
      }
      return ((const RayString *)(uintptr_t)value.payload)->hash;
    default:
      return (uint64_t)value.payload * UINT64_C(0x9e3779b97f4a7c15);
  }
}

static RayTableEntry *ray_runtime_table_create_entries(int64_t capacity)
{
  RayTableEntry *entries = (RayTableEntry *)malloc((size_t)capacity * sizeof(RayTableEntry));
  if (entries == NULL) {
    ray_runtime_error("out of memory");
    return NULL;
  }
  for (int64_t index = 0; index < capacity; index++) {
    entries[index].key.tag = RAY_RUNTIME_EMPTY_KEY_TAG;
    entries[index].key.payload = 0;
    entries[index].value = ray_null();
  }
  return entries;
}

static RayTableEntry *ray_runtime_table_find_entry(RayTable *table, RayValue key, uint64_t hash)
{
  int64_t mask = table->capacity - 1;
  int64_t index = (int64_t)(hash & (uint64_t)mask);
  for (;;) {
    RayTableEntry *entry = &table->entries[index];
    if (entry->key.tag == RAY_RUNTIME_EMPTY_KEY_TAG) {
      return entry;
    }
    if (ray_values_equal(entry->key, key)) {
      return entry;
    }
    index = (index + 1) & mask;
  }
}

static void ray_runtime_table_grow(RayTable *table)
{
  int64_t capacity = table->capacity * 2;
  RayTableEntry *entries = ray_runtime_table_create_entries(capacity);
  if (entries == NULL) {
    return;
  }
  int64_t mask = capacity - 1;
  for (int64_t index = 0; index < table->capacity; index++) {
    RayTableEntry *entry = &table->entries[index];
    if (entry->key.tag == RAY_RUNTIME_EMPTY_KEY_TAG) {
      continue;
    }
    int64_t slot = (int64_t)(ray_runtime_hash_value(entry->key) & (uint64_t)mask);
    while (entries[slot].key.tag != RAY_RUNTIME_EMPTY_KEY_TAG) {
      slot = (slot + 1) & mask;
    }
    entries[slot] = *entry;
  }
  free(table->entries);
  table->entries = entries;
  table->capacity = capacity;
  int64_t size = (int64_t)sizeof(RayTable) + capacity * (int64_t)sizeof(RayTableEntry);
  ray_runtime_allocated_since_collection += size - table->header.size;
  table->header.size = size;
}

static RayTable *ray_runtime_require_table(RayValue value)
{
  if (value.tag != RAY_TAG_TABLE || value.payload == 0) {
    ray_runtime_error("attempt to use a value that is not a table");
    return NULL;
  }
  return (RayTable *)(uintptr_t)value.payload;
}

static RayArray *ray_runtime_require_array(RayValue value)
{
  if (value.tag != RAY_TAG_ARRAY || value.payload == 0) {
    ray_runtime_error("attempt to use a value that is not an array");
    return NULL;
  }
  return (RayArray *)(uintptr_t)value.payload;
}

static RayClosure *ray_runtime_require_closure(RayValue value)
{
  if (value.tag != RAY_TAG_FUNCTION || value.payload == 0) {
    ray_runtime_error("attempt to use a value that is not a function");
    return NULL;
  }
  return (RayClosure *)(uintptr_t)value.payload;
}

static void ray_runtime_require_table_key(RayValue key)
{
  if (key.tag != RAY_TAG_STRING && key.tag != RAY_TAG_NUMBER && key.tag != RAY_TAG_BOOLEAN) {
    ray_runtime_error("table keys must be strings, numbers, or booleans");
  }
}

static void ray_runtime_array_reserve(RayArray *array, int64_t capacity)
{
  if (capacity < 0) {
    ray_runtime_error("array capacity is out of range");
    return;
  }
  if (capacity <= array->capacity) {
    return;
  }
  int64_t grown_capacity = array->capacity == 0 ? RAY_RUNTIME_ARRAY_CAPACITY_INITIAL : array->capacity;
  while (grown_capacity < capacity) {
    grown_capacity *= 2;
  }
  RayValue *elements = (RayValue *)realloc(array->elements, (size_t)grown_capacity * sizeof(RayValue));
  if (elements == NULL) {
    ray_runtime_error("out of memory");
    return;
  }
  for (int64_t index = array->capacity; index < grown_capacity; index++) {
    elements[index] = ray_null();
  }
  ray_runtime_allocated_since_collection += (grown_capacity - array->capacity) * (int64_t)sizeof(RayValue);
  array->elements = elements;
  array->capacity = grown_capacity;
  array->header.size = (int64_t)sizeof(RayArray) + grown_capacity * (int64_t)sizeof(RayValue);
}

static void ray_runtime_text_buffer_initialize(RayTextBuffer *buffer)
{
  buffer->bytes = NULL;
  buffer->length = 0;
  buffer->capacity = 0;
}

static void ray_runtime_text_buffer_reserve(RayTextBuffer *buffer, int64_t additional)
{
  int64_t required = buffer->length + additional + 1;
  if (required <= buffer->capacity) {
    return;
  }
  int64_t capacity = buffer->capacity == 0 ? RAY_RUNTIME_TEXT_BUFFER_CAPACITY_INITIAL : buffer->capacity;
  while (capacity < required) {
    capacity *= 2;
  }
  char *bytes = (char *)realloc(buffer->bytes, (size_t)capacity);
  if (bytes == NULL) {
    ray_runtime_error("out of memory");
    return;
  }
  buffer->bytes = bytes;
  buffer->capacity = capacity;
}

static void ray_runtime_text_buffer_append(RayTextBuffer *buffer, const char *bytes, int64_t length)
{
  if (length <= 0) {
    return;
  }
  ray_runtime_text_buffer_reserve(buffer, length);
  memcpy(buffer->bytes + buffer->length, bytes, (size_t)length);
  buffer->length += length;
  buffer->bytes[buffer->length] = '\0';
}

static void ray_runtime_text_buffer_append_text(RayTextBuffer *buffer, const char *text)
{
  ray_runtime_text_buffer_append(buffer, text, (int64_t)strlen(text));
}

static void ray_runtime_text_buffer_dispose(RayTextBuffer *buffer)
{
  free(buffer->bytes);
  buffer->bytes = NULL;
  buffer->length = 0;
  buffer->capacity = 0;
}

static void ray_runtime_format_number(double number, char *buffer, int64_t capacity)
{
  double normalized = number == 0.0 ? 0.0 : number;
  double magnitude = normalized < 0.0 ? -normalized : normalized;
  if (magnitude < 1e15 && normalized == (double)(int64_t)normalized) {
    snprintf(buffer, (size_t)capacity, "%.0f", normalized);
  } else {
    snprintf(buffer, (size_t)capacity, "%.14g", normalized);
  }
}

static void ray_runtime_append_value(RayTextBuffer *buffer, RayValue value)
{
  switch (value.tag) {
    case RAY_TAG_NULL:
      ray_runtime_text_buffer_append_text(buffer, "null");
      break;
    case RAY_TAG_BOOLEAN:
      ray_runtime_text_buffer_append_text(buffer, value.payload != 0 ? "true" : "false");
      break;
    case RAY_TAG_NUMBER: {
      char text[RAY_RUNTIME_NUMBER_TEXT_CAPACITY];
      ray_runtime_format_number(ray_number_value(value), text, RAY_RUNTIME_NUMBER_TEXT_CAPACITY);
      ray_runtime_text_buffer_append_text(buffer, text);
      break;
    }
    case RAY_TAG_STRING: {
      const RayString *string = (const RayString *)(uintptr_t)value.payload;
      ray_runtime_text_buffer_append(buffer, string->bytes, string->length);
      break;
    }
    case RAY_TAG_ARRAY: {
      const RayArray *array = (const RayArray *)(uintptr_t)value.payload;
      ray_runtime_text_buffer_append_text(buffer, "[");
      for (int64_t index = 0; index < array->length; index++) {
        if (index > 0) {
          ray_runtime_text_buffer_append_text(buffer, ", ");
        }
        ray_runtime_append_value(buffer, array->elements[index]);
      }
      ray_runtime_text_buffer_append_text(buffer, "]");
      break;
    }
    case RAY_TAG_TABLE: {
      char text[RAY_RUNTIME_NUMBER_TEXT_CAPACITY];
      snprintf(text, sizeof(text), "table: %p", (void *)(uintptr_t)value.payload);
      ray_runtime_text_buffer_append_text(buffer, text);
      break;
    }
    case RAY_TAG_FUNCTION: {
      char text[RAY_RUNTIME_NUMBER_TEXT_CAPACITY];
      snprintf(text, sizeof(text), "function: %p", (void *)(uintptr_t)value.payload);
      ray_runtime_text_buffer_append_text(buffer, text);
      break;
    }
    default:
      ray_runtime_text_buffer_append_text(buffer, "null");
      break;
  }
}

void ray_runtime_initialize(void)
{
  volatile char marker = 0;
  ray_runtime_stack_base = (uintptr_t)&marker;
  ray_runtime_collecting = 0;
  ray_runtime_allocated_since_collection = 0;
  ray_runtime_threshold = RAY_RUNTIME_THRESHOLD_INITIAL;
}

void ray_runtime_shutdown(void)
{
  RayObjectHeader *object = ray_runtime_objects;
  while (object != NULL) {
    RayObjectHeader *next_object = object->next_object;
    ray_runtime_release_object(object);
    object = next_object;
  }
  ray_runtime_objects = NULL;
  free(ray_runtime_roots);
  ray_runtime_roots = NULL;
  ray_runtime_root_count = 0;
  ray_runtime_root_capacity = 0;
  free(ray_runtime_mark_stack);
  ray_runtime_mark_stack = NULL;
  ray_runtime_mark_stack_count = 0;
  ray_runtime_mark_stack_capacity = 0;
  ray_runtime_allocated_since_collection = 0;
  ray_runtime_threshold = RAY_RUNTIME_THRESHOLD_INITIAL;
  ray_runtime_stack_base = 0;
}

RayValue ray_null(void)
{
  return ray_runtime_make_value(RAY_TAG_NULL, 0);
}

RayValue ray_boolean(int64_t value)
{
  return ray_runtime_make_value(RAY_TAG_BOOLEAN, value != 0 ? 1 : 0);
}

RayValue ray_number(double value)
{
  RayValue result;
  result.tag = RAY_TAG_NUMBER;
  result.payload = 0;
  memcpy(&result.payload, &value, sizeof(value));
  return result;
}

RayValue ray_string(const char *bytes, int64_t length)
{
  if (length < 0) {
    ray_runtime_error("string length must not be negative");
    return ray_null();
  }
  if (bytes == NULL && length > 0) {
    ray_runtime_error("string bytes must not be null");
    return ray_null();
  }
  int64_t size = (int64_t)sizeof(RayString) + length + 1;
  RayString *string = (RayString *)ray_runtime_allocate_object(RAY_OBJECT_KIND_STRING, size);
  if (string == NULL) {
    return ray_null();
  }
  string->length = length;
  if (length > 0) {
    memcpy(string->bytes, bytes, (size_t)length);
  }
  string->bytes[length] = '\0';
  string->hash = ray_runtime_hash_bytes(string->bytes, length);
  return ray_runtime_make_value(RAY_TAG_STRING, ray_runtime_payload_of(string));
}

double ray_number_value(RayValue value)
{
  double number = 0.0;
  memcpy(&number, &value.payload, sizeof(number));
  return number;
}

int64_t ray_boolean_value(RayValue value)
{
  return value.payload != 0 ? 1 : 0;
}

int64_t ray_is_truthy(RayValue value)
{
  if (value.tag == RAY_TAG_NULL) {
    return 0;
  }
  if (value.tag == RAY_TAG_BOOLEAN) {
    return value.payload != 0 ? 1 : 0;
  }
  return 1;
}

RayValue ray_concatenate(RayValue left, RayValue right)
{
  if ((left.tag != RAY_TAG_NUMBER && left.tag != RAY_TAG_STRING) || (right.tag != RAY_TAG_NUMBER && right.tag != RAY_TAG_STRING)) {
    ray_runtime_error("attempt to concatenate a value that is not a number or string");
    return ray_null();
  }
  RayTextBuffer buffer;
  ray_runtime_text_buffer_initialize(&buffer);
  ray_runtime_append_value(&buffer, left);
  ray_runtime_append_value(&buffer, right);
  RayValue result = ray_string(buffer.bytes, buffer.length);
  ray_runtime_text_buffer_dispose(&buffer);
  return result;
}

RayValue ray_to_string(RayValue value)
{
  if (value.tag == RAY_TAG_STRING) {
    return value;
  }
  RayTextBuffer buffer;
  ray_runtime_text_buffer_initialize(&buffer);
  ray_runtime_append_value(&buffer, value);
  RayValue result = ray_string(buffer.bytes, buffer.length);
  ray_runtime_text_buffer_dispose(&buffer);
  return result;
}

int64_t ray_values_equal(RayValue left, RayValue right)
{
  if (left.tag != right.tag) {
    return 0;
  }
  switch (left.tag) {
    case RAY_TAG_NULL:
      return 1;
    case RAY_TAG_BOOLEAN:
      return (left.payload != 0) == (right.payload != 0) ? 1 : 0;
    case RAY_TAG_NUMBER:
      return ray_number_value(left) == ray_number_value(right) ? 1 : 0;
    case RAY_TAG_STRING: {
      if (left.payload == right.payload) {
        return 1;
      }
      if (left.payload == 0 || right.payload == 0) {
        return 0;
      }
      const RayString *left_string = (const RayString *)(uintptr_t)left.payload;
      const RayString *right_string = (const RayString *)(uintptr_t)right.payload;
      if (left_string->length != right_string->length) {
        return 0;
      }
      return memcmp(left_string->bytes, right_string->bytes, (size_t)left_string->length) == 0 ? 1 : 0;
    }
    default:
      return left.payload == right.payload ? 1 : 0;
  }
}

void ray_print(RayValue value)
{
  RayTextBuffer buffer;
  ray_runtime_text_buffer_initialize(&buffer);
  ray_runtime_append_value(&buffer, value);
  if (buffer.length > 0) {
    fwrite(buffer.bytes, 1, (size_t)buffer.length, stdout);
  }
  fputc('\n', stdout);
  fflush(stdout);
  ray_runtime_text_buffer_dispose(&buffer);
}

RayValue ray_table_new(void)
{
  int64_t capacity = RAY_RUNTIME_TABLE_CAPACITY_INITIAL;
  int64_t size = (int64_t)sizeof(RayTable) + capacity * (int64_t)sizeof(RayTableEntry);
  RayTable *table = (RayTable *)ray_runtime_allocate_object(RAY_OBJECT_KIND_TABLE, size);
  if (table == NULL) {
    return ray_null();
  }
  table->entries = ray_runtime_table_create_entries(capacity);
  if (table->entries == NULL) {
    return ray_null();
  }
  table->capacity = capacity;
  table->count = 0;
  return ray_runtime_make_value(RAY_TAG_TABLE, ray_runtime_payload_of(table));
}

RayValue ray_table_get(RayValue table_value, RayValue key)
{
  RayTable *table = ray_runtime_require_table(table_value);
  if (table == NULL) {
    return ray_null();
  }
  RayTableEntry *entry = ray_runtime_table_find_entry(table, key, ray_runtime_hash_value(key));
  if (entry->key.tag == RAY_RUNTIME_EMPTY_KEY_TAG) {
    return ray_null();
  }
  return entry->value;
}

void ray_table_set(RayValue table_value, RayValue key, RayValue value)
{
  RayTable *table = ray_runtime_require_table(table_value);
  if (table == NULL) {
    return;
  }
  ray_runtime_require_table_key(key);
  uint64_t hash = ray_runtime_hash_value(key);
  RayTableEntry *entry = ray_runtime_table_find_entry(table, key, hash);
  if (entry->key.tag == RAY_RUNTIME_EMPTY_KEY_TAG) {
    if ((table->count + 1) * 4 > table->capacity * 3) {
      ray_runtime_table_grow(table);
      entry = ray_runtime_table_find_entry(table, key, hash);
    }
    entry->key = key;
    table->count += 1;
  }
  entry->value = value;
}

RayValue ray_array_new(void)
{
  RayArray *array = (RayArray *)ray_runtime_allocate_object(RAY_OBJECT_KIND_ARRAY, (int64_t)sizeof(RayArray));
  if (array == NULL) {
    return ray_null();
  }
  array->elements = NULL;
  array->length = 0;
  array->capacity = 0;
  ray_runtime_array_reserve(array, RAY_RUNTIME_ARRAY_CAPACITY_INITIAL);
  if (array->elements == NULL) {
    return ray_null();
  }
  return ray_runtime_make_value(RAY_TAG_ARRAY, ray_runtime_payload_of(array));
}

int64_t ray_array_length(RayValue array_value)
{
  RayArray *array = ray_runtime_require_array(array_value);
  if (array == NULL) {
    return 0;
  }
  return array->length;
}

RayValue ray_array_get(RayValue array_value, int64_t index)
{
  RayArray *array = ray_runtime_require_array(array_value);
  if (array == NULL) {
    return ray_null();
  }
  if (index < 0 || index >= array->length) {
    return ray_null();
  }
  return array->elements[index];
}

void ray_array_set(RayValue array_value, int64_t index, RayValue value)
{
  RayArray *array = ray_runtime_require_array(array_value);
  if (array == NULL) {
    return;
  }
  if (index < 0) {
    ray_runtime_error("array index must not be negative");
    return;
  }
  ray_runtime_array_reserve(array, index + 1);
  for (int64_t position = array->length; position < index; position++) {
    array->elements[position] = ray_null();
  }
  array->elements[index] = value;
  if (index >= array->length) {
    array->length = index + 1;
  }
}

void ray_array_push(RayValue array_value, RayValue value)
{
  RayArray *array = ray_runtime_require_array(array_value);
  if (array == NULL) {
    return;
  }
  ray_runtime_array_reserve(array, array->length + 1);
  array->elements[array->length] = value;
  array->length += 1;
}

RayValue ray_closure_new(void *function, int64_t capture_count)
{
  if (capture_count < 0) {
    ray_runtime_error("closure capture count must not be negative");
    return ray_null();
  }
  int64_t size = (int64_t)sizeof(RayClosure) + capture_count * (int64_t)sizeof(RayValue);
  RayClosure *closure = (RayClosure *)ray_runtime_allocate_object(RAY_OBJECT_KIND_CLOSURE, size);
  if (closure == NULL) {
    return ray_null();
  }
  closure->function = function;
  closure->capture_count = capture_count;
  for (int64_t index = 0; index < capture_count; index++) {
    closure->captures[index] = ray_null();
  }
  return ray_runtime_make_value(RAY_TAG_FUNCTION, ray_runtime_payload_of(closure));
}

void *ray_closure_function(RayValue closure_value)
{
  RayClosure *closure = ray_runtime_require_closure(closure_value);
  if (closure == NULL) {
    return NULL;
  }
  return closure->function;
}

void ray_closure_set_capture(RayValue closure_value, int64_t index, RayValue value)
{
  RayClosure *closure = ray_runtime_require_closure(closure_value);
  if (closure == NULL) {
    return;
  }
  if (index < 0 || index >= closure->capture_count) {
    ray_runtime_error("closure capture index is out of range");
    return;
  }
  closure->captures[index] = value;
}

RayValue ray_closure_get_capture(RayValue closure_value, int64_t index)
{
  RayClosure *closure = ray_runtime_require_closure(closure_value);
  if (closure == NULL) {
    return ray_null();
  }
  if (index < 0 || index >= closure->capture_count) {
    ray_runtime_error("closure capture index is out of range");
    return ray_null();
  }
  return closure->captures[index];
}

void ray_closure_set_capture_pointer(RayValue closure_value, int64_t index, RayValue *cell)
{
  RayClosure *closure = ray_runtime_require_closure(closure_value);
  if (closure == NULL) {
    return;
  }
  if (index < 0 || index >= closure->capture_count) {
    ray_runtime_error("closure capture index is out of range");
    return;
  }
  closure->captures[index].tag = RAY_TAG_NULL;
  closure->captures[index].payload = ray_runtime_payload_of(cell);
}

RayValue *ray_closure_get_capture_pointer(RayValue closure_value, int64_t index)
{
  RayClosure *closure = ray_runtime_require_closure(closure_value);
  if (closure == NULL) {
    return NULL;
  }
  if (index < 0 || index >= closure->capture_count) {
    ray_runtime_error("closure capture index is out of range");
    return NULL;
  }
  return (RayValue *)(uintptr_t)closure->captures[index].payload;
}

RayValue *ray_cell_new(void)
{
  RayCell *cell = (RayCell *)ray_runtime_allocate_object(RAY_OBJECT_KIND_CELL, (int64_t)sizeof(RayCell));
  if (cell == NULL) {
    return NULL;
  }
  cell->slot = ray_null();
  return &cell->slot;
}

int64_t ray_value_length(RayValue value)
{
  if (value.tag == RAY_TAG_STRING) {
    if (value.payload == 0) {
      ray_runtime_error("attempt to read the length of an invalid string");
      return 0;
    }
    return ((const RayString *)(uintptr_t)value.payload)->length;
  }
  if (value.tag == RAY_TAG_ARRAY) {
    RayArray *array = ray_runtime_require_array(value);
    if (array == NULL) {
      return 0;
    }
    return array->length;
  }
  ray_runtime_error("attempt to read the length of a value that has no length");
  return 0;
}

void ray_root_register(RayValue *slot)
{
  if (slot == NULL) {
    return;
  }
  if (ray_runtime_root_count == ray_runtime_root_capacity) {
    int64_t capacity = ray_runtime_root_capacity == 0 ? 8 : ray_runtime_root_capacity * 2;
    RayValue **roots = (RayValue **)realloc(ray_runtime_roots, (size_t)capacity * sizeof(RayValue *));
    if (roots == NULL) {
      ray_runtime_error("out of memory");
      return;
    }
    ray_runtime_roots = roots;
    ray_runtime_root_capacity = capacity;
  }
  ray_runtime_roots[ray_runtime_root_count] = slot;
  ray_runtime_root_count += 1;
}

void ray_root_unregister(RayValue *slot)
{
  for (int64_t index = 0; index < ray_runtime_root_count; index++) {
    if (ray_runtime_roots[index] == slot) {
      ray_runtime_root_count -= 1;
      ray_runtime_roots[index] = ray_runtime_roots[ray_runtime_root_count];
      return;
    }
  }
}

void ray_gc_collect(void)
{
  ray_runtime_collect();
}

int64_t ray_gc_live_bytes(void)
{
  int64_t total = 0;
  for (RayObjectHeader *object = ray_runtime_objects; object != NULL; object = object->next_object) {
    total += object->size;
  }
  return total;
}

void ray_runtime_error(const char *message)
{
  fprintf(stderr, "runtime error: %s\n", message);
  fflush(stderr);
  exit(1);
}
