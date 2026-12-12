from shop.tax import with_tax


def test_with_tax():
    assert with_tax(100) == 110.0
