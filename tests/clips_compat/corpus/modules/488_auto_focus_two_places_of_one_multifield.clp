; `(s ?x $?)` and `(s $? ?x)` are one pattern to CLIPS. A new match is there for the
; `not` before the `exists` passes anything on, so neither rule takes the focus.
(defmodule MAIN (export ?ALL))
(deftemplate t (multislot s))
(deffacts d (go))
(defmodule A (import MAIN ?ALL))
(defrule first (declare (auto-focus TRUE))
  (exists (t (s ?x $?)) (test (numberp ?x))) (not (and (t (s $? ?z)) (test (numberp ?z)))) =>
  (printout t "first" crlf))
(defrule last (declare (auto-focus TRUE))
  (exists (t (s $? ?x)) (test (numberp ?x))) (not (and (t (s ?z $?)) (test (numberp ?z)))) =>
  (printout t "last" crlf))
(defrule both (declare (auto-focus TRUE))
  (exists (t (s ?x $?)) (test (numberp ?x))) (exists (t (s $? ?z)) (test (oddp ?z))) =>
  (printout t "both" crlf))
