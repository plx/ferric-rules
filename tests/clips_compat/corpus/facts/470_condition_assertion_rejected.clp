; An assert in a condition is checked, even in a branch that never runs.
(deftemplate item (slot n (type INTEGER) (range 1 5)))
(defrule r (test (if FALSE then (assert (item (n 99))) else TRUE)) => (printout t "unexpected" crlf))
