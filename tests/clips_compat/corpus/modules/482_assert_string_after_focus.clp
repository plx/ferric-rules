; `assert-string`, `eval` and computed names resolve in the module that `focus`
; made current; what the rule itself names stays bound to the rule's module.
(defmodule MAIN (export ?ALL))
(deftemplate item (slot x))
(defglobal ?*g* = main)
(deffunction who () main-who)
(defrule start =>
  (focus A)
  (assert (item (x 1)))
  (assert-string "(only (x 3))")
  (printout t (who) " " ?*g* " " (eval "?*g*") " " (funcall (sym-cat a-who)) crlf)
  (bind ?*g* changed)
  (printout t ?*g* " " (eval "?*g*") crlf))
(defmodule A (import MAIN deftemplate ?ALL))
(deftemplate only (slot x))
(defglobal ?*g* = a)
(deffunction a-who () a-who)
(defrule seen (only (x ?x)) (item (x ?y)) => (printout t "seen " ?x " " ?y " " ?*g* crlf))
