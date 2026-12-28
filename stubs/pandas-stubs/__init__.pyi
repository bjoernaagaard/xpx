from collections.abc import Sequence
from typing import Any, Literal, overload

from pandas.core.frame import DataFrame
from pandas.core.series import Series

__all__ = ["DataFrame", "Series", "concat", "merge", "options", "set_option"]

class _PlottingOptions:
    backend: str

class _Options:
    plotting: _PlottingOptions

options: _Options

@overload
def concat(objs: Sequence[DataFrame], *args: Any, **kwargs: Any) -> DataFrame: ...
@overload
def concat(objs: Sequence[Series], *, axis: Literal[0, "index"] = ...) -> Series: ...
@overload
def concat(objs: Any, *args: Any, **kwargs: Any) -> Any: ...
def merge(left: DataFrame, right: DataFrame, *args: Any, **kwargs: Any) -> DataFrame: ...
def set_option(pat: str, value: Any) -> None: ...
