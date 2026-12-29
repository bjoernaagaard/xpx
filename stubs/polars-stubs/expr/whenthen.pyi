from typing import Any

from polars.expr.expr import Expr

class When:
    def then(self, statement: Any) -> Then: ...

class Then(Expr):
    def otherwise(self, statement: Any) -> Expr: ...
