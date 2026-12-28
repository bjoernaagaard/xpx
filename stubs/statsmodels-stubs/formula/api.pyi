from typing import Any

from statsmodels.api import GLM
from statsmodels.regression.linear_model import OLS

def ols(formula: str, data: Any, *args: Any, **kwargs: Any) -> OLS: ...
def glm(formula: str, data: Any, *args: Any, **kwargs: Any) -> GLM: ...
