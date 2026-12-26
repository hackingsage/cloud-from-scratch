#include <stdio.h>
#include <stdlib.h>

struct cart {
    int prices[4];
    const char *owner;
    int count;
};

void add_item(struct cart *cart, int price) {
    cart->prices[cart->count++] = price;
}

int main(void) {
    struct cart *cart = calloc(1, sizeof *cart);
    cart->owner = "somebody";
    int prices[] = {100, 250, 80, 40, 250};
    for (int i = 0; i < 5; i++)
        add_item(cart, prices[i]);
    printf("%s has %d things\n", cart->owner, cart->count);
    return 0;
}
