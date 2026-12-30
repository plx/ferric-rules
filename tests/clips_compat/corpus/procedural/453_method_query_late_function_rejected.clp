;; A method query cannot call a function that the source defines after it.
;; Level: boundary
;; Covers: defmethod, method-query, deffunction, unknown-call, source-order, compile-time-validation
(defmethod size ((?x INTEGER (big ?x))) big)
(deffunction big (?x) (> ?x 100))
(defrule show => (printout t (big 3) crlf))
