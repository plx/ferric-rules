;; Expressions in connected field constraints can be nested as deeply as anywhere else.
;; Level: boundary
;; Covers: return-value-constraint, predicate-constraint, or-constraint, not-constraint, nested-calls
(deffacts d (a 15) (a 16) (a 70))
(defrule equal (a ?x&=(+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 1)))))))))))))))) => (printout t "equal " ?x crlf))
(defrule other (a ?x&~=(+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 1)))))))))))))))) => (printout t "other " ?x crlf))
(defrule either (a ?x&70|~80&=(+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 1))))))))))))))) => (printout t "either " ?x crlf))
(defrule neither (a ?x&~70&~=(+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 1))))))))))))))) => (printout t "neither " ?x crlf))
(defrule predicate (a ?x&70|~80&~:(neq ?x (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 (+ 1 1)))))))))))))))) => (printout t "predicate " ?x crlf))
