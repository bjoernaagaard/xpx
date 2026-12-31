import warnings
from warnings import catch_warnings, simplefilter


def capture_warnings() -> int:
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")  # xpd: catch-warnings-action
        warnings.warn("example", stacklevel=2)
        return len(caught)


def suppress_user_warnings() -> None:
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", UserWarning)  # xpd: catch-warnings-action
        warnings.warn("example", stacklevel=2)


def direct_import_filter() -> None:
    with catch_warnings(record=False):
        simplefilter("error", FutureWarning)  # xpd: catch-warnings-action
        warnings.warn("example", FutureWarning, stacklevel=2)


def unchanged_cases(flag: bool, custom_filter: object) -> None:
    with warnings.catch_warnings(action="error"):
        warnings.simplefilter("ignore")
        warnings.warn("example", stacklevel=2)
    with warnings.catch_warnings(record=flag):
        warnings.simplefilter("always")
        warnings.warn("example", stacklevel=2)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
    with warnings.catch_warnings():
        warnings.warn("example", stacklevel=2)
        warnings.simplefilter("ignore")
    with warnings.catch_warnings():
        warnings.filterwarnings("ignore", message="partial")
        warnings.warn("example", stacklevel=2)
    assert custom_filter is not None
