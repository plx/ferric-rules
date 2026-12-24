; The argument count of a deffunction call is checked when it is loaded.
(deffunction f (?a ?b) (+ ?a ?b))
(defrule r => (printout t "start" crlf) (f 1) (printout t "after" crlf))
