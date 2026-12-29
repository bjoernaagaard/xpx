from typing import Any
from scipy.optimize import OptimizeResult

class OdeResult(OptimizeResult):
    y: Any
    sol: Any
