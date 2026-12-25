; The late rule finds the match of the old pattern before its `not` lets anything
; pass, so it does not take the focus.
(defmodule MAIN (export ?ALL))
(deftemplate t (multislot s))
(deftemplate b (slot v))
(defrule old (t (s ?x $?)) => (printout t "old " ?x crlf))
(deffacts d (b (v 1)) (t (s 1 2)))
(defmodule A (import MAIN ?ALL))
