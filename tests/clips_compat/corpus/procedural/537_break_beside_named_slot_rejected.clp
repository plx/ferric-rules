; The slot is no condition, and the break is in no loop.
(deftemplate task (slot if))
(defrule r (a ?x) (test (progn (if FALSE then (assert (task (if 1)))) (break) TRUE)) =>)
