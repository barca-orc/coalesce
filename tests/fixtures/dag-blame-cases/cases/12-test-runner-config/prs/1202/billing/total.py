import warnings


def total(net):
    warnings.warn('total() moves next year', DeprecationWarning)
    return net + 1


MAX_NET = 10_000
