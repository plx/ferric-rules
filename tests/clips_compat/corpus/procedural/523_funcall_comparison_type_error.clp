; A single operand of a comparison still has to be a number.
(defmethod g ((?x INTEGER)) ?x)
(defrule r => (printout t "before" crlf) (printout t (funcall < a) crlf) (printout t "never" crlf))
(defrule s (declare (salience -1)) => (printout t "never" crlf))
