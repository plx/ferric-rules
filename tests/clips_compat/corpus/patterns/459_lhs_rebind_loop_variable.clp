; A condition cannot rebind the variable of a loop that surrounds the `bind`.
(deffacts d (n 1))
(defrule r (n ?x) (test (progn (loop-for-count (?i 1 2) do (bind ?i 3)) TRUE))
  => (printout t "unexpected" crlf))
