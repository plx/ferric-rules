; Unlike the other listing commands, `facts` stops the rule when its module
; does not exist.
(deffunction show (?module) (facts ?module) (printout t "unreached" crlf))
(deffacts d (a))
(defrule r (a) =>
  (facts MAIN 1)
  (show NOWHERE)
  (printout t "unreached" crlf))
(defrule later (declare (salience -5)) (a) => (printout t "unreached" crlf))
