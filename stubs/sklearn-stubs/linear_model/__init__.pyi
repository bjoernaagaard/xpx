from typing import Any

from sklearn.linear_model._logistic import LogisticRegression as LogisticRegression, LogisticRegressionCV as LogisticRegressionCV
from sklearn.linear_model._stochastic_gradient import SGDClassifier as SGDClassifier

class Ridge:
    def __init__(self, *args: Any, **kwargs: Any) -> None: ...
