from typing import Any

from statsforecast import models

__all__ = ["StatsForecast", "models"]

class StatsForecast:
    def __init__(self, models: Any, freq: Any, *args: Any, **kwargs: Any) -> None: ...
    def forecast(self, *args: Any, **kwargs: Any) -> Any: ...
    def forecast_fitted_values(self) -> Any: ...
