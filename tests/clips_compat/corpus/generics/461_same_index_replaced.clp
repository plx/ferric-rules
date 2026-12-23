;; A new method with a used index replaces the method that had it, whether or
;; not their restrictions are the same.
;; Level: boundary
;; Covers: defmethod, method redefinition, explicit indices
(defmethod g 3 ((?x INTEGER)) (str-cat "int " ?x))
(defmethod g 3 ((?x INTEGER)) (str-cat "int again " ?x))
(defmethod g 3 ((?x STRING)) (str-cat "string " ?x))
(defmethod g ((?x INTEGER)) (str-cat "auto " ?x))
(defrule r =>
  (printout t (g 1) ", " (g "s") crlf)
  (printout t (call-specific-method g 3 "t") ", " (call-specific-method g 4 5) crlf))
