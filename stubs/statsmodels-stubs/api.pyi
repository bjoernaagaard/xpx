from typing import Any

from statsmodels.regression.linear_model import OLS

class _Families:
    class Poisson:
        def __init__(self, *args: Any, **kwargs: Any) -> None: ...

class GLM:
    def __init__(self, endog: Any, exog: Any, family: Any = ..., *args: Any, **kwargs: Any) -> None: ...
    @classmethod
    def from_formula(cls, formula: str, data: Any, *args: Any, **kwargs: Any) -> GLM: ...
    def fit(self, *args: Any, **kwargs: Any) -> Any: ...

class _VARResults: ...

class _VAR:
    def __init__(self, endog: Any, *args: Any, **kwargs: Any) -> None: ...
    def fit(self, *args: Any, **kwargs: Any) -> _VARResults: ...

class _TsaApi:
    VAR: type[_VAR]

families: _Families
tsa: _TsaApi

__all__ = ["GLM", "OLS", "families", "tsa"]
