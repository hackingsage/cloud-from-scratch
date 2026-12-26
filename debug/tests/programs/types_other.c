struct opaque { int inside; const char *word; };
static struct opaque one = {12, "visible"};
int elsewhere = 13;
struct opaque *make_opaque(void) { return &one; }
