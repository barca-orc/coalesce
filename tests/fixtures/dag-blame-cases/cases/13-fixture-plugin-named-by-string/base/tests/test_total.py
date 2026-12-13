from billing.total import total


def test_total(order):
    assert total(order) == 2
