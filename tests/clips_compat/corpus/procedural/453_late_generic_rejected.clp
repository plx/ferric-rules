;; A body cannot call a generic function whose first method comes after it.
;; Level: boundary
;; Covers: defmethod, deffunction, implicit-generic, unknown-call, source-order, compile-time-validation
(deffunction total (?a ?b) (+ (size ?a) (size ?b)))
(defmethod size ((?x INTEGER)) ?x)
(defrule show => (printout t (size 3) crlf))
