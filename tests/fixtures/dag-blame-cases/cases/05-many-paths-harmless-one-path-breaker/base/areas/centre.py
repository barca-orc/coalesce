from billing.discount import rate
from utils.fmt import two


def centre():
    return two(rate())
