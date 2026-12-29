from typing import Any
from scipy.optimize import OptimizeResult

class BVPResult(OptimizeResult):
    y: Any
    sol: Any
