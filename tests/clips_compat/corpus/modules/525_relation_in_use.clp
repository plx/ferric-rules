; A deftemplate can replace a relation of its module once nothing uses that, not even
; another module that imports it. The `p` of C is another relation.
(defmodule A (export deftemplate p))
(defrule A::first (p ?x) => (printout t "A " ?x crlf))
(defmodule B (import A deftemplate p))
(defrule B::use (p ?x) => (printout t "B " ?x crlf))
(defmodule C)
(deffacts C::d (p c))
(defrule C::use (p ?x) => (printout t "C " ?x crlf))
(defrule MAIN::go => (focus C))
