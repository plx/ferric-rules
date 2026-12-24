; A dynamic default reads the globals that the asserting rule is bound to. Its
; `eval` text and construct lists use the current module.
(defmodule MAIN (export ?ALL))
(defglobal ?*g* = main)
(deftemplate item (slot bound (default-dynamic ?*g*))
  (slot text (default-dynamic (eval "?*g*")))
  (multislot rules (default-dynamic (get-defrule-list))))
(defmethod gm ((?x (printout t "query " (get-defrule-list) crlf))) (get-defrule-list))
(defrule start =>
  (assert (item))
  (focus B)
  (assert (item))
  (printout t (gm 1) crlf)
  (facts *))
(defmodule B (import MAIN deftemplate ?ALL) (import MAIN defgeneric ?ALL))
(defglobal ?*g* = b)
(defrule b1 => (do-for-all-facts ((?f item)) TRUE (retract ?f)) (assert (item)) (facts *))
