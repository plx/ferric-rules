;; An `exists` or double negation with a general predicate holds while any fact passes it.
(defrule e (exists (foo ?x&:(> (* ?x ?x) 4))) => (printout t "exists on" crlf))
(defrule nn (not (not (foo ?x&:(> (* ?x ?x) 4)))) => (printout t "notnot on" crlf))
(defrule s1 (declare (salience -1)) ?p <- (phase 1) => (retract ?p) (printout t "assert 1" crlf) (assert (foo 1) (phase 2)))
(defrule s2 (declare (salience -1)) ?p <- (phase 2) => (retract ?p) (printout t "assert 3 4" crlf) (assert (foo 3) (foo 4) (phase 3)))
(defrule s3 (declare (salience -1)) ?p <- (phase 3) ?f <- (foo 3) => (retract ?p ?f) (printout t "retract 3" crlf) (assert (phase 4)))
(defrule s4 (declare (salience -1)) ?p <- (phase 4) ?f <- (foo 4) => (retract ?p ?f) (printout t "retract 4" crlf) (assert (phase 5)))
(defrule s5 (declare (salience -1)) ?p <- (phase 5) => (retract ?p) (printout t "assert 5" crlf) (assert (foo 5)))
(deffacts d (phase 1))
