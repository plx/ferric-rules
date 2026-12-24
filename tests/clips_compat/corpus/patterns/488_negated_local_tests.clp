; A negated or existential pattern whose tests read nothing else is decided by the
; matches that were found at the assertion. A retraction evaluates nothing.
(deffunction check (?x) (printout t "check " ?x crlf) (> ?x 1))
(defrule none (go ?n) (not (item ?x&:(check ?x))) => (printout t "none " ?n crlf))
(defrule some (go ?n) (exists (item ?x&:(check ?x))) => (printout t "some " ?n crlf))
(defrule leading (not (item ?x&:(check ?x))) => (printout t "leading" crlf))
(deffacts d (item 1) (go 1) (item 2) (item 3) (go 2))
(defrule drop (declare (salience -5)) ?f <- (item ?x) =>
  (printout t "drop " ?x crlf) (retract ?f))
(defrule z (declare (salience -10)) => (printout t "done" crlf))
