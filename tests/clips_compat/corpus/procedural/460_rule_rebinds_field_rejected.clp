; A read above the loop does not make the bind of its field valid either.
(defrule r =>
  (if FALSE then (printout t ?x crlf))
  (progn$ (?x (create$ a b)) (bind ?x 7) (printout t ?x " ")))
