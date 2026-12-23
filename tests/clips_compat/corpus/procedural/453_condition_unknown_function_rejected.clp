;; A condition cannot call an unknown function.
;; Level: boundary
;; Covers: defrule, predicate-constraint, compile-time-validation
(deffacts d (a 5))
(defrule r (a ?x&:(missing ?x)) => (printout t "matched" crlf))
