; The condition of `high` is an error for (reading bad), which ends the reset
; before (unasserted).
(deffacts seed (limit 10) (reading bad) (unasserted))
(defrule high
    (limit ?max)
    (reading ?value&:(> ?value ?max))
    =>
    (assert (high ?value)))
(defrule limited
    (limit ?)
    =>
    (assert (limited)))
