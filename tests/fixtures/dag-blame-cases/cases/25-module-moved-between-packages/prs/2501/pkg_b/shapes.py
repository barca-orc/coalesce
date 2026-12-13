from pathlib import Path


def sizes():
    return Path(__file__).with_name('sizes.txt').read_text().split()
