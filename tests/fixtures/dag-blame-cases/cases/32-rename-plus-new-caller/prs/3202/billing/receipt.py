from billing import rates


def receipt(value):
    return value + rates.rate()
