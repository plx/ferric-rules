; Initializers run module by module, not in load order, and reads see the values already restored.
(defmodule MAIN (export ?ALL))
(defglobal ?*seq* = 0)
(deffunction next () (bind ?*seq* (+ ?*seq* 1)) ?*seq*)
(defmodule A (import MAIN ?ALL) (export ?ALL))
(defglobal A ?*a1* = (next))
(defglobal MAIN ?*m1* = (next))
(defglobal A ?*a2* = (next))
(defglobal MAIN ?*m2* = (next))
(defrule A::show
  (declare (auto-focus TRUE))
  =>
  (printout t "a1=" ?*a1* " m1=" ?*m1* " a2=" ?*a2* " m2=" ?*m2* " seq=" ?*seq* crlf))
