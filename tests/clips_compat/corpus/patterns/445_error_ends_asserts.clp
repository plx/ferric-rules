; CLIPS reads an `assert` of several facts as one `assert` each, so an error in a
; condition for the first ends the action before the others.
(defrule positive (item ?x&:(> ?x 0)) => (printout t "positive " ?x crlf))
(defrule audit (audit ?n) => (printout t "audit " ?n crlf))
(defrule go
  ?go <- (go ?x) => (retract ?go) (assert (item ?x) (audit ?x)) (printout t "after" crlf))
