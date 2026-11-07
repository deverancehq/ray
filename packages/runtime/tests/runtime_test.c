#include "ray_runtime.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define ASSERT_TRUE(condition)                                                       \
  do {                                                                               \
    if (!(condition)) {                                                              \
      fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #condition);           \
      exit(1);                                                                       \
    }                                                                                \
  } while (0)

static RayValue ray_test_not_a_number(void)
{
  uint64_t bits = UINT64_C(0x7ff8000000000000);
  double number = 0.0;
  memcpy(&number, &bits, sizeof(number));
  return ray_number(number);
}

static RayValue ray_test_string_from_text(const char *text)
{
  return ray_string(text, (int64_t)strlen(text));
}

static void test_value_tagging(void)
{
  RayValue nothing = ray_null();
  ASSERT_TRUE(nothing.tag == RAY_TAG_NULL);
  ASSERT_TRUE(nothing.payload == 0);
  ASSERT_TRUE(ray_is_truthy(nothing) == 0);

  RayValue yes = ray_boolean(1);
  RayValue no = ray_boolean(0);
  RayValue coerced = ray_boolean(42);
  ASSERT_TRUE(yes.tag == RAY_TAG_BOOLEAN);
  ASSERT_TRUE(yes.payload == 1);
  ASSERT_TRUE(no.payload == 0);
  ASSERT_TRUE(coerced.payload == 1);
  ASSERT_TRUE(ray_boolean_value(yes) == 1);
  ASSERT_TRUE(ray_boolean_value(no) == 0);
  ASSERT_TRUE(ray_boolean_value(coerced) == 1);
  ASSERT_TRUE(ray_is_truthy(yes) == 1);
  ASSERT_TRUE(ray_is_truthy(no) == 0);

  RayValue number = ray_number(3.5);
  ASSERT_TRUE(number.tag == RAY_TAG_NUMBER);
  ASSERT_TRUE(ray_number_value(number) == 3.5);
  ASSERT_TRUE(ray_number_value(ray_number(-0.125)) == -0.125);
  ASSERT_TRUE(ray_number_value(ray_number(0.0)) == 0.0);
  ASSERT_TRUE(ray_number_value(ray_number(1024.0)) == 1024.0);
  ASSERT_TRUE(number.payload != 0);
  ASSERT_TRUE(ray_is_truthy(ray_number(0.0)) == 1);
  ASSERT_TRUE(ray_is_truthy(ray_test_string_from_text("value")) == 1);
}

static void test_strings(void)
{
  const char first_bytes[5] = {'a', 'b', '\0', 'c', 'd'};
  const char second_bytes[5] = {'a', 'b', '\0', 'c', 'e'};
  RayValue string = ray_string(first_bytes, 5);
  ASSERT_TRUE(string.tag == RAY_TAG_STRING);
  ASSERT_TRUE(ray_values_equal(string, ray_string(first_bytes, 5)) == 1);
  ASSERT_TRUE(ray_values_equal(string, ray_string(first_bytes, 4)) == 0);
  ASSERT_TRUE(ray_values_equal(string, ray_string(second_bytes, 5)) == 0);
  ASSERT_TRUE(ray_value_length(string) == 5);

  RayValue empty = ray_string("", 0);
  ASSERT_TRUE(empty.tag == RAY_TAG_STRING);
  ASSERT_TRUE(ray_values_equal(empty, ray_string(NULL, 0)) == 1);
  ASSERT_TRUE(ray_values_equal(empty, ray_string("x", 1)) == 0);
  ASSERT_TRUE(ray_value_length(empty) == 0);

  RayValue alpha = ray_test_string_from_text("abcdefghijklmnopqrstuvwxyz");
  RayValue beta = ray_test_string_from_text("abcdefghijklmnopqrstuvwxyz");
  ASSERT_TRUE(ray_values_equal(alpha, beta) == 1);
  ASSERT_TRUE(ray_value_length(alpha) == 26);
  ASSERT_TRUE(ray_to_string(alpha).tag == RAY_TAG_STRING);
  ASSERT_TRUE(ray_values_equal(ray_to_string(alpha), alpha) == 1);
}

static void test_tables(void)
{
  RayValue table = ray_table_new();
  ASSERT_TRUE(table.tag == RAY_TAG_TABLE);
  ASSERT_TRUE(ray_table_get(table, ray_test_string_from_text("missing")).tag == RAY_TAG_NULL);

  char key_text[32];
  for (int64_t key_index = 0; key_index < 500; key_index++) {
    snprintf(key_text, sizeof(key_text), "key%lld", (long long)key_index);
    ray_table_set(table, ray_test_string_from_text(key_text), ray_number((double)key_index));
  }
  for (int64_t key_index = 0; key_index < 500; key_index++) {
    snprintf(key_text, sizeof(key_text), "key%lld", (long long)key_index);
    RayValue found = ray_table_get(table, ray_test_string_from_text(key_text));
    ASSERT_TRUE(found.tag == RAY_TAG_NUMBER);
    ASSERT_TRUE(ray_number_value(found) == (double)key_index);
  }
  for (int64_t key_index = 0; key_index < 500; key_index += 2) {
    snprintf(key_text, sizeof(key_text), "key%lld", (long long)key_index);
    ray_table_set(table, ray_test_string_from_text(key_text), ray_number(-(double)key_index));
  }
  for (int64_t key_index = 0; key_index < 500; key_index++) {
    snprintf(key_text, sizeof(key_text), "key%lld", (long long)key_index);
    RayValue found = ray_table_get(table, ray_test_string_from_text(key_text));
    double expected = key_index % 2 == 0 ? -(double)key_index : (double)key_index;
    ASSERT_TRUE(ray_number_value(found) == expected);
  }
  ASSERT_TRUE(ray_table_get(table, ray_test_string_from_text("key500")).tag == RAY_TAG_NULL);

  ray_table_set(table, ray_number(1.0), ray_test_string_from_text("one"));
  ASSERT_TRUE(ray_values_equal(ray_table_get(table, ray_number(1.0)), ray_test_string_from_text("one")));
  ray_table_set(table, ray_number(1.0), ray_test_string_from_text("uno"));
  ASSERT_TRUE(ray_values_equal(ray_table_get(table, ray_number(1.0)), ray_test_string_from_text("uno")));
  ASSERT_TRUE(ray_table_get(table, ray_number(2.0)).tag == RAY_TAG_NULL);
  ray_table_set(table, ray_number(0.5), ray_test_string_from_text("half"));
  ASSERT_TRUE(ray_values_equal(ray_table_get(table, ray_number(0.5)), ray_test_string_from_text("half")));

  ray_table_set(table, ray_boolean(1), ray_test_string_from_text("yes"));
  ray_table_set(table, ray_boolean(0), ray_test_string_from_text("no"));
  ASSERT_TRUE(ray_values_equal(ray_table_get(table, ray_boolean(1)), ray_test_string_from_text("yes")));
  ASSERT_TRUE(ray_values_equal(ray_table_get(table, ray_boolean(0)), ray_test_string_from_text("no")));
  ASSERT_TRUE(ray_values_equal(ray_table_get(table, ray_boolean(1)), ray_test_string_from_text("no")) == 0);
}

static void test_arrays(void)
{
  RayValue array = ray_array_new();
  ASSERT_TRUE(array.tag == RAY_TAG_ARRAY);
  ASSERT_TRUE(ray_array_length(array) == 0);
  ASSERT_TRUE(ray_value_length(array) == 0);
  ASSERT_TRUE(ray_array_get(array, 0).tag == RAY_TAG_NULL);

  for (int64_t index = 0; index < 100; index++) {
    ray_array_push(array, ray_number((double)index));
  }
  ASSERT_TRUE(ray_array_length(array) == 100);
  ASSERT_TRUE(ray_value_length(array) == 100);
  ASSERT_TRUE(ray_number_value(ray_array_get(array, 42)) == 42.0);
  ASSERT_TRUE(ray_array_get(array, 100).tag == RAY_TAG_NULL);
  ASSERT_TRUE(ray_array_get(array, -1).tag == RAY_TAG_NULL);

  ray_array_set(array, 10, ray_test_string_from_text("ten"));
  ASSERT_TRUE(ray_values_equal(ray_array_get(array, 10), ray_test_string_from_text("ten")));
  ASSERT_TRUE(ray_array_length(array) == 100);

  ray_array_set(array, 150, ray_number(9.0));
  ASSERT_TRUE(ray_array_length(array) == 151);
  ASSERT_TRUE(ray_array_get(array, 120).tag == RAY_TAG_NULL);
  ASSERT_TRUE(ray_number_value(ray_array_get(array, 150)) == 9.0);
  ASSERT_TRUE(ray_array_get(array, 151).tag == RAY_TAG_NULL);
}

static void test_concatenation(void)
{
  ASSERT_TRUE(ray_values_equal(ray_concatenate(ray_test_string_from_text("value"), ray_number(42.0)), ray_test_string_from_text("value42")));
  ASSERT_TRUE(ray_values_equal(ray_concatenate(ray_number(1.5), ray_test_string_from_text("x")), ray_test_string_from_text("1.5x")));
  ASSERT_TRUE(ray_values_equal(ray_concatenate(ray_number(2.0), ray_number(3.0)), ray_test_string_from_text("23")));
  RayValue empty = ray_concatenate(ray_string("", 0), ray_string("", 0));
  ASSERT_TRUE(empty.tag == RAY_TAG_STRING);
  ASSERT_TRUE(ray_value_length(empty) == 0);
  RayValue joined = ray_concatenate(ray_test_string_from_text("alpha"), ray_test_string_from_text("beta"));
  ASSERT_TRUE(ray_values_equal(joined, ray_test_string_from_text("alphabeta")));
  ASSERT_TRUE(ray_value_length(joined) == 9);
}

static void test_equality(void)
{
  ASSERT_TRUE(ray_values_equal(ray_null(), ray_null()) == 1);
  ASSERT_TRUE(ray_values_equal(ray_boolean(1), ray_boolean(1)) == 1);
  ASSERT_TRUE(ray_values_equal(ray_boolean(1), ray_boolean(0)) == 0);
  ASSERT_TRUE(ray_values_equal(ray_number(5.0), ray_number(5.0)) == 1);
  ASSERT_TRUE(ray_values_equal(ray_number(5.0), ray_number(6.0)) == 0);
  ASSERT_TRUE(ray_values_equal(ray_number(0.0), ray_number(-0.0)) == 1);

  RayValue not_a_number = ray_test_not_a_number();
  ASSERT_TRUE(ray_values_equal(not_a_number, not_a_number) == 0);
  ASSERT_TRUE(ray_values_equal(not_a_number, ray_number(0.0)) == 0);

  ASSERT_TRUE(ray_values_equal(ray_test_string_from_text("same"), ray_test_string_from_text("same")) == 1);
  ASSERT_TRUE(ray_values_equal(ray_test_string_from_text("same"), ray_test_string_from_text("diff")) == 0);

  RayValue table = ray_table_new();
  RayValue other_table = ray_table_new();
  ASSERT_TRUE(ray_values_equal(table, table) == 1);
  ASSERT_TRUE(ray_values_equal(table, other_table) == 0);

  RayValue array = ray_array_new();
  RayValue other_array = ray_array_new();
  ASSERT_TRUE(ray_values_equal(array, array) == 1);
  ASSERT_TRUE(ray_values_equal(array, other_array) == 0);

  RayValue closure = ray_closure_new(NULL, 0);
  RayValue other_closure = ray_closure_new(NULL, 0);
  ASSERT_TRUE(ray_values_equal(closure, closure) == 1);
  ASSERT_TRUE(ray_values_equal(closure, other_closure) == 0);

  ASSERT_TRUE(ray_values_equal(ray_null(), ray_boolean(0)) == 0);
  ASSERT_TRUE(ray_values_equal(ray_boolean(0), ray_null()) == 0);
  ASSERT_TRUE(ray_values_equal(ray_number(1.0), ray_test_string_from_text("1")) == 0);
  ASSERT_TRUE(ray_values_equal(table, array) == 0);
  ASSERT_TRUE(ray_values_equal(array, closure) == 0);
  ASSERT_TRUE(ray_values_equal(other_table, other_table) == 1);
}

static void test_rendering(void)
{
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_null()), ray_test_string_from_text("null")));
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_boolean(1)), ray_test_string_from_text("true")));
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_boolean(0)), ray_test_string_from_text("false")));
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_number(42.0)), ray_test_string_from_text("42")));
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_number(-7.0)), ray_test_string_from_text("-7")));
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_number(0.5)), ray_test_string_from_text("0.5")));
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_number(0.0)), ray_test_string_from_text("0")));
  ASSERT_TRUE(ray_values_equal(ray_to_string(ray_number(1e20)), ray_test_string_from_text("1e+20")));

  RayValue array = ray_array_new();
  ray_array_push(array, ray_number(1.0));
  ray_array_push(array, ray_test_string_from_text("two"));
  ray_array_push(array, ray_null());
  ASSERT_TRUE(ray_values_equal(ray_to_string(array), ray_test_string_from_text("[1, two, null]")));

  RayValue nested = ray_array_new();
  ray_array_push(nested, ray_number(2.0));
  RayValue outer = ray_array_new();
  ray_array_push(outer, nested);
  ASSERT_TRUE(ray_values_equal(ray_to_string(outer), ray_test_string_from_text("[[2]]")));

  RayValue table = ray_table_new();
  char expected_table[64];
  snprintf(expected_table, sizeof(expected_table), "table: %p", (void *)(uintptr_t)table.payload);
  ASSERT_TRUE(ray_values_equal(ray_to_string(table), ray_test_string_from_text(expected_table)));

  RayValue closure = ray_closure_new(NULL, 0);
  char expected_function[64];
  snprintf(expected_function, sizeof(expected_function), "function: %p", (void *)(uintptr_t)closure.payload);
  ASSERT_TRUE(ray_values_equal(ray_to_string(closure), ray_test_string_from_text(expected_function)));
  ASSERT_TRUE(ray_closure_function(closure) == NULL);
}

static void test_registered_root(void)
{
  RayValue *slot = (RayValue *)malloc(sizeof(RayValue));
  ASSERT_TRUE(slot != NULL);
  *slot = ray_table_new();
  RayValue key = ray_test_string_from_text("rootkey");
  RayValue stored = ray_test_string_from_text("rootvalue");
  ray_table_set(*slot, key, stored);
  ray_root_register(slot);
  ray_gc_collect();
  ASSERT_TRUE(ray_values_equal(ray_table_get(*slot, key), stored));
  ray_gc_collect();
  ASSERT_TRUE(ray_values_equal(ray_table_get(*slot, key), ray_test_string_from_text("rootvalue")));
  ray_root_unregister(slot);
  free(slot);
}

static void test_stack_references(void)
{
  RayValue table = ray_table_new();
  RayValue array = ray_array_new();
  RayValue text = ray_test_string_from_text("stack");
  RayValue closure = ray_closure_new(NULL, 2);
  ray_table_set(table, text, array);
  ray_array_push(array, text);
  ray_array_push(array, closure);
  ray_closure_set_capture(closure, 0, text);
  ray_gc_collect();
  ASSERT_TRUE(ray_values_equal(ray_table_get(table, text), array));
  ASSERT_TRUE(ray_array_length(array) == 2);
  ASSERT_TRUE(ray_values_equal(ray_array_get(array, 0), text));
  ASSERT_TRUE(ray_values_equal(ray_closure_get_capture(closure, 0), text));
  ray_gc_collect();
  ray_array_push(array, text);
  ASSERT_TRUE(ray_array_length(array) == 3);
  ASSERT_TRUE(ray_gc_live_bytes() > 0);
}

static RayValue test_build_closure_with_cell(void)
{
  RayValue closure = ray_closure_new(NULL, 1);
  RayValue *cell = ray_cell_new();
  ASSERT_TRUE(cell != NULL);
  ASSERT_TRUE(cell->tag == RAY_TAG_NULL);
  ASSERT_TRUE(cell->payload == 0);
  *cell = ray_test_string_from_text("cellvalue");
  ray_closure_set_capture_pointer(closure, 0, cell);
  return closure;
}

static void test_cells(void)
{
  RayValue closure = test_build_closure_with_cell();
  ray_gc_collect();
  RayValue *cell = ray_closure_get_capture_pointer(closure, 0);
  ASSERT_TRUE(cell != NULL);
  ASSERT_TRUE(ray_values_equal(*cell, ray_test_string_from_text("cellvalue")));
  ASSERT_TRUE(ray_value_length(*cell) == 9);

  *cell = ray_number(12.0);
  ray_gc_collect();
  RayValue *again = ray_closure_get_capture_pointer(closure, 0);
  ASSERT_TRUE(again == cell);
  ASSERT_TRUE(ray_number_value(*again) == 12.0);
  ASSERT_TRUE(ray_values_equal(*cell, ray_number(12.0)));

  RayValue *direct = ray_cell_new();
  ASSERT_TRUE(direct != NULL);
  *direct = ray_array_new();
  ray_array_push(*direct, ray_number(1.0));
  ray_array_push(*direct, ray_number(2.0));
  ray_gc_collect();
  ASSERT_TRUE(ray_value_length(*direct) == 2);
  ASSERT_TRUE(ray_number_value(ray_array_get(*direct, 1)) == 2.0);
}

static void test_capture_pointers(void)
{
  RayValue closure = ray_closure_new(NULL, 3);
  RayValue *cell = ray_cell_new();
  ASSERT_TRUE(cell != NULL);
  ray_closure_set_capture_pointer(closure, 0, cell);
  ASSERT_TRUE(ray_closure_get_capture_pointer(closure, 0) == cell);
  ASSERT_TRUE(ray_closure_get_capture(closure, 0).tag == RAY_TAG_NULL);

  *cell = ray_number(7.0);
  ASSERT_TRUE(ray_number_value(*ray_closure_get_capture_pointer(closure, 0)) == 7.0);

  RayValue text = ray_test_string_from_text("inline");
  ray_closure_set_capture(closure, 1, text);
  ASSERT_TRUE(ray_values_equal(ray_closure_get_capture(closure, 1), text));
  ASSERT_TRUE(ray_closure_get_capture(closure, 2).tag == RAY_TAG_NULL);

  ray_closure_set_capture(closure, 2, text);
  ray_gc_collect();
  ASSERT_TRUE(ray_values_equal(*ray_closure_get_capture_pointer(closure, 0), ray_number(7.0)));
  ASSERT_TRUE(ray_values_equal(ray_closure_get_capture(closure, 1), ray_test_string_from_text("inline")));
  ASSERT_TRUE(ray_values_equal(ray_closure_get_capture(closure, 2), ray_test_string_from_text("inline")));
  ASSERT_TRUE(ray_closure_get_capture_pointer(closure, 1) != cell);
}

int main(void)
{
  ray_runtime_initialize();
  test_value_tagging();
  test_strings();
  test_tables();
  test_arrays();
  test_concatenation();
  test_equality();
  test_rendering();
  test_registered_root();
  test_stack_references();
  test_cells();
  test_capture_pointers();
  ray_runtime_shutdown();
  printf("runtime tests passed\n");
  return 0;
}
