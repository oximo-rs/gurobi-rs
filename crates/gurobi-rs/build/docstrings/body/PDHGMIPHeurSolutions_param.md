Limits the number of solutions found by the PDHG MIP heuristic. This heuristic runs a branch-and-bound search in which
node relaxations are solved using PDHG, and searches for high-quality feasible solutions.

The heuristic can use a GPU when `PDHGGPU` is set.

Only affects mixed integer programming (MIP) models.