;; A seed cannot call a function that the source defines after it.
;; Level: boundary
;; Covers: deffacts, assertion-expression, deffunction, source-order, compile-time-validation
(deffacts d (p (late)))
(deffunction late () 3)
(defrule show (p ?x) => (printout t "p " ?x crlf))
