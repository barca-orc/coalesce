import time


def spin():
    start = time.monotonic()
    sum(range(1000))
    return time.monotonic() - start
