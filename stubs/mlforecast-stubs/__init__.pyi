from typing import Any

from mlforecast import utils

__all__ = ["MLForecast", "utils"]

class MLForecast:
    def __init__(self, models: Any, freq: Any, *args: Any, **kwargs: Any) -> None: ...
    def fit(self, df: Any, *args: Any, **kwargs: Any) -> MLForecast: ...
    def predict(self, h: int, *args: Any, **kwargs: Any) -> Any: ...
