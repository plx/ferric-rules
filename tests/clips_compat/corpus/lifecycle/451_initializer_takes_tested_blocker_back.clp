; A negation that starts a rule matches when the reset comes to it. A fact that
; an initializer asserts and takes back before does not release it, so its test
; CE is not evaluated then either.
(defglobal ?*tests* = 0)
(deffunction tested () (bind ?*tests* (+ ?*tests* 1)) TRUE)
(deffunction come-and-go () (bind ?fact (assert (a 1))) (retract ?fact) 1)
(defglobal ?*first* = (come-and-go))
(defrule none (not (a ?)) (test (tested)) => (printout t "none" crlf))
(defrule count (declare (salience -1)) => (printout t ?*tests* " tests" crlf))
(deffacts d (b))
(defrule block (declare (salience -2)) (b) =>
  (bind ?fact (assert (a 2)))
  (retract ?fact)
  (printout t "back" crlf))
