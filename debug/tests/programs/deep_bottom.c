volatile int deepest;

int bottom(int n) {
    deepest = n;
    return n * 2;
}
