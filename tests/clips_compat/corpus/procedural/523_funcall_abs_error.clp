; A builtin that checks its own argument count stops the rule.
(defmethod g ((?x INTEGER)) ?x)
(defrule r => (printout t "before" crlf) (printout t (funcall abs 1 2) crlf) (printout t "never" crlf))
(defrule s (declare (salience -1)) => (printout t "never" crlf))
