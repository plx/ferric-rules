;; A deffunction body cannot call a function that the source defines after it.
;; Level: boundary
;; Covers: deffunction, unknown-call, source-order, compile-time-validation
(deffunction area (?x) (square ?x))
(deffunction square (?x) (* ?x ?x))
(defrule show => (printout t (square 3) crlf))
