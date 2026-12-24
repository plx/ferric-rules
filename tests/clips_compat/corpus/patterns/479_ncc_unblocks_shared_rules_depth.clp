(deffacts seed (item 1) (item 2) (item 3) (a 1) (b) (go))
(defrule r1 (item ?x) (not (and (a ?) (b))) => (printout t "r1 " ?x crlf))
(defrule r2 (item ?x) (not (and (a ?) (b))) => (printout t "r2 " ?x crlf))
(defrule zap (declare (salience 10)) ?f <- (b) => (retract ?f))
