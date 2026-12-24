(deftemplate p (slot n))
(defrule r ?x <- (p) => (printout t ?x:n crlf))
