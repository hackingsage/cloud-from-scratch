#include <stdio.h>
#include <stdlib.h>

struct cart {
    int prices[4];
    char *owner;
    int count;
};

static int total;

static int discount(int price) {
    if (price > 200)
        return price / 10;
    return 0;
}

void add_item(struct cart *cart, int price) {
    cart->prices[cart->count++] = price;
    total += price - discount(price);
}

int sum(const struct cart *cart) {
    int result = 0;
    for (int i = 0; i < cart->count; i++) {
        result += cart->prices[i];
    }

    return result;
}

int main(void) {
    struct cart *cart = calloc(1, sizeof *cart);
    cart->owner = "somebody";
    add_item(cart, 100);
    add_item(cart, 250);
    add_item(cart, 80);
    int result = sum(cart);
    printf("%s pays %d of %d\n", cart->owner, total, result);
    free(cart);
    return 0;
}
