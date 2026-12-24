; A literal is never a multifield, so the loop does not load.
(defrule r => (progn$ (?v 3) (printout t "body " ?v crlf)))
