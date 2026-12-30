;; A test cannot call a function that the source defines after it.
;; Level: boundary
;; Covers: defrule, deffunction, test, unknown-call, source-order, compile-time-validation
(deffacts d (a 5))
(defrule show (a ?x) (test (big ?x)) => (printout t "big" crlf))
(deffunction big (?x) (> ?x 3))
