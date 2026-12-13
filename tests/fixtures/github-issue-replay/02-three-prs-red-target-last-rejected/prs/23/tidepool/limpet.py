"""limpet helpers."""

LIMPET_STEP = 1


def limpet_level(depth):
    return depth * LIMPET_STEP


def limpet_count(rows):
    return len(rows)
