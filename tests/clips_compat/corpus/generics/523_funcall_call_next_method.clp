; call-next-method has no parser of its own, so funcall can call it. As a sort
; predicate it takes no arguments.
(defmethod m ((?x INTEGER)) (printout t "integer " ?x crlf) (funcall call-next-method))
(defmethod m ((?x NUMBER)) (printout t "number " ?x crlf) done)
(defrule r =>
  (printout t (m 3) crlf)
  (printout t (sort call-next-method 1 2) crlf)
  (printout t (sort next-methodp 1 2) crlf))
