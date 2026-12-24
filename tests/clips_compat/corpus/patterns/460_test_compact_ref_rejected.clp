(deftemplate p (slot n))
(defrule r ?x <- (p) (test (eq ?x:n 1)) => (printout t loaded crlf))
