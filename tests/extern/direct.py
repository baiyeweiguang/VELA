from array import array
from time import perf_counter_ns


def add(a, b):
    return a + b


def invoke(f):
    return f()


def batch(n):
    xs = array("f", [0.5]) * n
    return len(xs) + xs[0] + xs[-1]


for name, count, operation in [
    ("scalar", 100000, lambda i: add(i & 31, 22)),
    ("closure", 100000, lambda i: invoke(lambda: i + 1)),
    ("xyz", 100, lambda i: batch(12288)),
    ("pcm", 100, lambda i: batch(96000)),
]:
    for _ in range(23):
        total = 0
        t = perf_counter_ns()
        for i in range(count):
            total += operation(i)
        print(name, count, perf_counter_ns() - t, total)
