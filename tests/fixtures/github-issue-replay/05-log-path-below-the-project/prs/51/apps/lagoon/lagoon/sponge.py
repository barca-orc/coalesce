"""sponge helpers."""

SPONGE_STEP = 1


def sponge_level(depth):
    return depth * SPONGE_STEP


def pores(size):
    return size * 2
