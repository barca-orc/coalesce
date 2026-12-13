"""Tide table. The table must be extended by hand every year."""

LAST_YEAR = 2024


def high_tide(year, day):
    if year > LAST_YEAR:
        raise LookupError(f"no tide table for {year}")
    return (day * 50) % 1440
