; A rule cannot rebind the field variable of `progn$`.
(defrule r =>
  (progn$ (?x (create$ 1 2)) (bind ?x 3) (printout t "unexpected " ?x crlf)))
