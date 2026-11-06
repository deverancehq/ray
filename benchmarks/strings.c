#include <stdio.h>
#include <string.h>

int main(void)
{
    double total = 0;
    char label[64];

    for (double index = 1; index <= 200000; index += 1) {
        snprintf(label, sizeof(label), "value-%.0f", index);
        total += (double)strlen(label);
    }

    printf("%.0f\n", total);
    return 0;
}
