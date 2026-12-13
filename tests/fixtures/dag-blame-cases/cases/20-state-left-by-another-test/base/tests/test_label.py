from billing.label import label


def test_label():
    assert label(5) == '5 usd'
