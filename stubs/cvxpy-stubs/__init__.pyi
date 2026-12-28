from typing import Any

from cvxpy.expressions.expression import Expression
from cvxpy.expressions.variable import Variable

__all__ = ["Expression", "Variable", "quad_form", "reshape", "sum"]

def sum(expr: Any, *args: Any, **kwargs: Any) -> Expression: ...
def reshape(expr: Any, shape: Any, *args: Any, **kwargs: Any) -> Expression: ...
def quad_form(x: Any, P: Any, *args: Any, **kwargs: Any) -> Expression: ...
