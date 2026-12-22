// The upgraded tool of test_ad26_packages.py: names its version and records each run in the project.
#include <stdio.h>

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    FILE *f = fopen("log", "a");
    if (!f || fprintf(f, "%d %s\n", VERSION, argv[1]) < 0 || fclose(f)) return 2;
    printf("%s %d %s\n", argv[0], VERSION, argv[1]);
    return 0;
}
