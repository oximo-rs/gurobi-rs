We consider this feature a preview in this release. This means that it is fully tested and supported, but will likely
undergo significant changes in subsequent Gurobi technical or major releases, potentially including breaking changes in
API, behavior and packaging.

Determines the value of the first barrier parameter used by the NL barrier method. A small value is often more suitable
when a starting point is provided that is close to the optimal solution (see also `NLBarStartPush` ).

Only affects the NL barrier algorithm