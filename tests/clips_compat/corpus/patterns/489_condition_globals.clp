; A condition is bound to the defglobal its rule can see, whatever module is
; current when it is matched.
(defmodule MAIN (export deftemplate ?ALL))
(deftemplate p (slot x))
(defglobal ?*limit* = 100)
(deffacts d (p (x 5)))
(defrule go => (focus B) (assert (p (x 50))))
(defmodule B (import MAIN deftemplate ?ALL))
(defglobal ?*limit* = 3)
(defrule tested (p (x ?x)) (test (> ?x ?*limit*)) => (printout t "tested " ?x " " ?*limit* crlf))
(defrule constrained (p (x ?x&:(> ?x ?*limit*))) => (printout t "constrained " ?x crlf))
