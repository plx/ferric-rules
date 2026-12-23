(deftemplate pair (slot a) (slot b))
(defrule r (pair (a ?x&:(neq ?x ?y)) (b ?y)) => (printout t loaded crlf))
