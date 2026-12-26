int middle(int n, int (*next)(int)) {
    char room[100];
    for (int i = 0; i < 100; i++) room[i] = (char)(n + i);
    int result = next(room[5]);
    return result + room[n + 1];
}
