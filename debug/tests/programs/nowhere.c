typedef int (*function)(int);

int call_it(function f) {
    int result = f(1);
    return result + 1;
}

int main(void) {
    return call_it(0);
}
