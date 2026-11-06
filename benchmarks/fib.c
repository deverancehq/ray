#include <stdio.h>

double fib(double value)
{
    if (value < 2) {
        return value;
    }
    return fib(value - 1) + fib(value - 2);
}

int main(void)
{
    printf("%.0f\n", fib(30));
    return 0;
}
