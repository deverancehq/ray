/* `math` and `bits`. Floats travel as the bit patterns of doubles. */
#include <math.h>
#include <string.h>
#include "ray.h"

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

static Val whole(double d) {
    if (!(d >= -9.2233720368547758e18 && d < 9.2233720368547758e18))
        ray_panic("the number does not fit in Integer", "");
    return (Val)d;
}

Val ray_math_squareRoot(Val v) { return bits(sqrt(real(v))); }
Val ray_math_power(Val base, Val exponent) { return bits(pow(real(base), real(exponent))); }
Val ray_math_logarithm(Val v) { return bits(log(real(v))); }
Val ray_math_exponential(Val v) { return bits(exp(real(v))); }
Val ray_math_sine(Val v) { return bits(sin(real(v))); }
Val ray_math_cosine(Val v) { return bits(cos(real(v))); }
Val ray_math_tangent(Val v) { return bits(tan(real(v))); }
Val ray_math_floor(Val v) { return whole(floor(real(v))); }
Val ray_math_ceiling(Val v) { return whole(ceil(real(v))); }
Val ray_math_round(Val v) { return whole(round(real(v))); }

Val ray_bits_both(Val a, Val b) { return a & b; }
Val ray_bits_either(Val a, Val b) { return a | b; }
Val ray_bits_differ(Val a, Val b) { return a ^ b; }
Val ray_bits_invert(Val v) { return ~v; }

static void places_in_range(int64_t places) {
    if (places < 0 || places > 63) ray_panic("shift places go from 0 to 63", "");
}

Val ray_bits_shiftLeft(Val v, int64_t places) {
    places_in_range(places);
    return (Val)((uint64_t)v << places);
}

Val ray_bits_shiftRight(Val v, int64_t places) {
    places_in_range(places);
    return (Val)((uint64_t)v >> places);
}
