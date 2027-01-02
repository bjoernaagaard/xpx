import re

WORD = re.compile(r"hello")


def find(text: str) -> re.Match[str] | None:
    return WORD.search(text, re.IGNORECASE)  # xpd: python/regex-flag-as-position
