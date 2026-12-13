# Licence: example, see LICENCE.txt
"""kelp helpers."""

KELP_STEP = 1


def kelp_level(depth):
    return depth * KELP_STEP


def kelp_count(rows):
    return len(rows)
