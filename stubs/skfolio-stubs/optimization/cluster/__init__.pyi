from skfolio.optimization.hierarchical import (
    HierarchicalRiskParity as HierarchicalRiskParity,
    SchurComplementary as SchurComplementary,
    HierarchicalEqualRiskContribution as HierarchicalEqualRiskContribution,
    NestedClustersOptimization as NestedClustersOptimization,
)

from skfolio.optimization import BaseOptimization

class BaseHierarchicalOptimization(BaseOptimization): ...
