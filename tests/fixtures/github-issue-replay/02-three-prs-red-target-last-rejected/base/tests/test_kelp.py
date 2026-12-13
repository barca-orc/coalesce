import datetime

from tidepool import kelp, tides


def test_kelp_level():
    assert kelp.kelp_level(2) == 2


def test_kelp_tide_today():
    assert tides.high_tide(datetime.date.today().year, 1) == 50


def test_kelp_tide_tomorrow():
    assert tides.high_tide(datetime.date.today().year, 2) == 100
