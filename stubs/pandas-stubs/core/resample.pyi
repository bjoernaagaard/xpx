from typing import Any, Generic, TypeVar

_NDFrameT = TypeVar("_NDFrameT")

class Resampler(Generic[_NDFrameT]):
    def last(self, *args: Any, **kwargs: Any) -> _NDFrameT: ...
