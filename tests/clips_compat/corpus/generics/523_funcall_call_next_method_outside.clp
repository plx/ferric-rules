; Outside a method there is no next one.
(defrule r => (printout t "before" crlf) (printout t (funcall call-next-method) crlf))
