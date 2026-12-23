;; A test cannot name a defglobal that the source defines after it.
;; Level: boundary
;; Covers: defrule, defglobal, test, source-order, compile-time-validation
(deffacts d (a 5))
(defrule r (a ?x) (test (> ?x ?*late*)) => (printout t "over" crlf))
(defglobal ?*late* = 3)
