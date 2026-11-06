#include <stdio.h>

int main(void)
{
    double total = 0;

    for (double index = 1; index <= 10000000; index += 1) {
        total += index;
    }

    printf("%.0f\n", total);
    return 0;
}
