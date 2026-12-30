;; A rule action cannot call a function that the source defines after it.
;; Level: boundary
;; Covers: defrule, deffunction, unknown-call, source-order, compile-time-validation
(defrule show => (printout t (square 3) crlf))
(deffunction square (?x) (* ?x ?x))
