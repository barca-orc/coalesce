RATE = 0.1


def with_tax(amount):
    return round(amount * (1 + RATE), 2)
