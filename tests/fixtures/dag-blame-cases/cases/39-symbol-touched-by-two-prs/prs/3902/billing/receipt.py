from billing.rounding import round_total


def receipt(value):
    return round_total(value, places=1)


TITLE = 'Receipt'
