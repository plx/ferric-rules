; The same holds for the field variable of `progn$` in a constraint.
(deffacts d (n 1))
(defrule r (n ?x&:(progn (progn$ (?f (create$ 1 2)) (bind ?f 3)) TRUE))
  => (printout t "unexpected" crlf))
