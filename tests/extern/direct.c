#define _POSIX_C_SOURCE 200809L
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

static long long now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return t.tv_sec * 1000000000LL + t.tv_nsec;
}

static double add(double a, double b) { return a + b; }
static double (*volatile call_add)(double, double) = add;
static double scalar(int i) { return call_add(i & 31, 22); }

static double next(const int *i) { return *i + 1; }
static double (*volatile invoke)(const int *) = next;
static double closure(int i) { return invoke(&i); }

static double probe(const float *xs, int n) { return n + xs[0] + xs[n - 1]; }
static double (*volatile call_probe)(const float *, int) = probe;
static double batch(int n) {
    float *xs = malloc(sizeof(float) * n);
    if (!xs) abort();
    for (int i = 0; i < n; i++) xs[i] = 0.5f;
    double value = call_probe(xs, n);
    free(xs);
    return value;
}

static void bench(const char *name, int count, double (*op)(int), int n) {
    for (int r = 0; r < 23; r++) {
        double sum = 0;
        long long t = now();
        for (int i = 0; i < count; i++) sum += op(n ? n : i);
        printf("%s %d %lld %.0f\n", name, count, now() - t, sum);
    }
}

int main(void) {
    bench("scalar", 100000, scalar, 0);
    bench("closure", 100000, closure, 0);
    bench("xyz", 100, batch, 12288);
    bench("pcm", 100, batch, 96000);
}
