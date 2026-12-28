from typing import Any, TypeAlias, TypeVar

from numpy import dtype, generic, ndarray

_ScalarT = TypeVar("_ScalarT", bound=generic)
NDArray: TypeAlias = ndarray[Any, dtype[_ScalarT]]
