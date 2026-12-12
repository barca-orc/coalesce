from shop.labels import label


def test_label():
    assert label(' red mug ') == '[Red Mug]'
