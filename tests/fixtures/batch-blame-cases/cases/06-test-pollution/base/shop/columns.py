_known = None


def known_columns(db):
    global _known
    if _known is None:
        _known = set(db['columns'])
    return _known
