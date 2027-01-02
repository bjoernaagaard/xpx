import time
from datetime import date, datetime


def read_dates(text: str) -> None:
    datetime.strptime(text, "%-m/%-d/%Y")  # xpd: strptime-format-flag
    datetime.strptime(text, "%#d %B %Y")  # xpd: strptime-format-flag
    date.strptime(text, "%_m-%02d-%4Y")  # xpd: strptime-format-flag
    time.strptime(text, "%-H:%M")  # xpd: strptime-format-flag
    datetime.strptime(text, "%m/%d/%Y")
    datetime.strptime(text, "%%-d %Y")
    datetime.strptime(text, "%Y-%m-%dT%H:%M:%S%:z")
    datetime.strptime(text, "%^b %Y")
    datetime.now().strftime("%-d %B %Y")
