;; A method body cannot call a function that the source defines after it.
;; Level: boundary
;; Covers: defmethod, deffunction, unknown-call, source-order, compile-time-validation
(defmethod area ((?x INTEGER)) (square ?x))
(deffunction square (?x) (* ?x ?x))
(defrule show => (printout t (square 3) crlf))
