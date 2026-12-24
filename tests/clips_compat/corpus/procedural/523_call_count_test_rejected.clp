; The argument count of a deffunction call is checked when it is loaded.
(deffunction f (?a ?b) (+ ?a ?b))
(defrule r (p ?x) (test (f 1)) => (printout t "fired" crlf))
