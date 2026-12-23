; Commands evaluate their arguments, at the prompt and inside an expression, and
; `run` fires its rules in place.
(defmodule MAIN (export ?ALL))
(defglobal ?*one* = 1 ?*half* = 1.5 ?*module* = M)
(deffacts d (a) (b))
(defrule r1 (a) => (printout t "r1" crlf))
(defrule r2 (b) => (printout t "r2" crlf))
(deffunction go () (printout t "go" crlf) (run) (printout t "ran" crlf) 7)
(defmodule M (import MAIN ?ALL))
(deftemplate mt (slot x))
(deffacts md (mt (x 1)))
(defrule mr (mt) => (printout t "mr" crlf))
