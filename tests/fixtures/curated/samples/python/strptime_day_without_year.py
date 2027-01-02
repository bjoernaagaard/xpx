import datetime
import time
from datetime import UTC, date
from time import strptime


def parse_syslog_records(line: str, fmt: str, parts: tuple[str, ...]) -> None:
    time.strptime(line, "%b %d %H:%M:%S")  # xpd: strptime-day-without-year
    datetime.datetime.strptime(line, "%m/%d").replace(tzinfo=UTC)  # xpd: strptime-day-without-year
    date.strptime(line, "%d %B")  # xpd: strptime-day-without-year
    datetime.time.strptime(line, "%H:%M %d")  # xpd: strptime-day-without-year
    strptime(line, "%e %m")  # xpd: strptime-day-without-year

    datetime.datetime.strptime(line, "%Y-%m-%d")
    datetime.datetime.strptime(line, "%y %m-%d")
    datetime.datetime.strptime(line, "%G-W%V-%u %d")
    datetime.datetime.strptime(line, "%%d %m")
    datetime.datetime.strptime(line, "%j")
    datetime.datetime.strptime(line, "%m")
    datetime.datetime.strptime(line, "%c")
    datetime.datetime.strptime(line, fmt)
    datetime.datetime.strptime(*parts, "%m/%d")
