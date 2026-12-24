; A retract with an error in an earlier target gives FALSE for the functions in the
; conditions that a later target leads to. A test CE that had failed when the
; negated fact came is not evaluated again, so `not-bad` only becomes active if
; the fact came before its partner.
(deffunction bad (?x) (printout t "bad " ?x crlf) (eq ?x zz))
(defrule not-bad (sym ?x) (not (b)) (test (not (bad ?x))) => (printout t "not-bad " ?x crlf))
(defrule group (sym ?x) (not (and (b) (sym ?))) (test (not (bad ?x))) => (printout t "group " ?x crlf))
(defrule r (declare (salience 10)) (go) ?f <- (b) => (retract none ?f))
