"""sponge helpers."""

SPONGE_STEP = 1  # metres


def sponge_level(depth):
    return depth * SPONGE_STEP
