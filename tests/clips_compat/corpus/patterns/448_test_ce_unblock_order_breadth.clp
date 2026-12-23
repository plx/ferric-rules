(defrule plain (a ?x) (not (z)) => (printout t "plain " ?x crlf))
(defrule tested (a ?x) (not (z)) (test (> ?x 0)) => (printout t "tested " ?x crlf))
(defrule release (declare (salience 9)) ?f <- (z) => (retract ?f))
(deffacts f (z) (a 5) (a 6))
