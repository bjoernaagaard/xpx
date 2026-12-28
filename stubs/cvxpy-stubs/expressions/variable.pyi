from typing import Any

from cvxpy.expressions.expression import Expression

class Variable(Expression):
    def __init__(self, shape: Any = ..., *args: Any, **kwargs: Any) -> None: ...
