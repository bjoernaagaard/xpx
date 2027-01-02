import traceback
from traceback import format_exception_only


def format_summary(error: BaseException) -> str:
    return traceback.format_exception_only(error)[-1].strip()  # xpd: exception-only-last-line


def format_typed_last_line(error: BaseException) -> str:
    return format_exception_only(type(error), error)[-1]  # xpd: exception-only-last-line


def format_explicit_false(error: BaseException) -> str:
    return traceback.format_exception_only(error, show_group=False)[-1]  # xpd: exception-only-last-line


def format_all_lines(error: BaseException) -> str:
    return "".join(traceback.format_exception_only(error)).strip()


def format_one_line(error: BaseException) -> str:
    return f"{type(error).__name__}: {error}"


def format_first_line(error: BaseException) -> str:
    return traceback.format_exception_only(error)[0]


def format_other_slice(error: BaseException) -> tuple[str, list[str]]:
    second_last = traceback.format_exception_only(error)[-2]
    tail = traceback.format_exception_only(error)[-1:]
    return second_last, tail


def format_group_last_line(error: BaseException) -> str:
    return traceback.format_exception_only(error, show_group=True)[-1]
