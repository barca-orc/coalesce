from billing.rates import base_rate


def quote(value):
    return value + base_rate()
