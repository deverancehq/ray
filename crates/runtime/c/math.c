/* `std.math` over the bit patterns of doubles. */
#include <math.h>
#include <string.h>
#include "rose.h"

static double real(Val v) {
    double d;
    memcpy(&d, &v, 8);
    return d;
}

static Val bits(double d) {
    Val v;
    memcpy(&v, &d, 8);
    return v;
}

Val rose_float_absolute(Val v) { return bits(fabs(real(v))); }
Val rose_square_root(Val v) { return bits(sqrt(real(v))); }
Val rose_power(Val base, Val exponent) { return bits(pow(real(base), real(exponent))); }
Val rose_floor(Val v) { return bits(floor(real(v))); }
Val rose_ceiling(Val v) { return bits(ceil(real(v))); }
Val rose_round(Val v) { return bits(round(real(v))); }
