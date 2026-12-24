(defrule r1 (a $? ?x $?) => (printout t "r1 " ?x crlf))
(defrule r2 (go) (a $? ?x $?) => (printout t "r2 " ?x crlf))
(deffacts d (go) (a 1 2 3))
