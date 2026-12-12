from shop.shipping import cost


def test_cost():
    assert cost(1) == 6.0
    assert cost(3) == 10.0
