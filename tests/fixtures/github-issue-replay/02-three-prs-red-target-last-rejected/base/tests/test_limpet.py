import datetime

from tidepool import limpet, tides


def test_limpet_level():
    assert limpet.limpet_level(2) == 2


def test_limpet_tide_today():
    assert tides.high_tide(datetime.date.today().year, 1) == 50


def test_limpet_tide_tomorrow():
    assert tides.high_tide(datetime.date.today().year, 2) == 100
