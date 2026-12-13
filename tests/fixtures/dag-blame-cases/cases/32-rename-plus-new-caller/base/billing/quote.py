from billing.rates import rate


def quote(value):
    return value + rate()
